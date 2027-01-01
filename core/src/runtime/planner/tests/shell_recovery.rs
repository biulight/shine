//! Shell recovery regressions.
use super::*;
use crate::action::ActionKindV1;
use crate::runtime::SHELL_OPERATION_JOURNAL_FILE;

async fn shell_manifest(runtime: &CoreRuntime<InMemoryHost>) -> ShellManifest {
    ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap()
}

async fn has_demo_receipt(runtime: &CoreRuntime<InMemoryHost>) -> bool {
    shell_manifest(runtime)
        .await
        .find("shell/demo/demo")
        .is_some()
}

fn fail_next_shell_manifest_write(runtime: &CoreRuntime<InMemoryHost>) {
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
}

async fn approve_and_install_shell(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
    plan: &PlanV1,
) {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .install_shells_approved(request, &approval)
        .await
        .unwrap();
}

async fn approve_and_upgrade_shell(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
    plan: &PlanV1,
) {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .upgrade_shells_approved(request, &approval)
        .await
        .unwrap();
}

async fn approve_and_uninstall_shell(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
    plan: &PlanV1,
) -> ShellUninstallReport {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .unwrap()
}

async fn install_with_failing_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
    approval: &PlanApprovalV1,
) {
    fail_next_shell_manifest_write(runtime);
    let error = runtime
        .install_shells_approved(request, approval)
        .await
        .err()
        .expect("injected shell manifest write failure");
    assert!(
        format!("{error:#}").contains("failed to write shell manifest"),
        "{error:#}"
    );
}

async fn uninstall_with_failing_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
    approval: &PlanApprovalV1,
) {
    fail_next_shell_manifest_write(runtime);
    let error = runtime
        .uninstall_shells_approved(request, approval)
        .await
        .err()
        .expect("injected shell manifest write failure");
    assert!(
        format!("{error:#}").contains("failed to write shell manifest"),
        "{error:#}"
    );
}

async fn approve_and_recover_shell(
    runtime: &CoreRuntime<InMemoryHost>,
    plan: &PlanV1,
) -> crate::runtime::ShellRecoveryReportV1 {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .recover_shell_operation_approved(&approval)
        .await
        .unwrap()
}

async fn install_demo_with_receipt(runtime: &CoreRuntime<InMemoryHost>) -> ShellManifestEntry {
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(runtime, install, &plan).await;
    shell_manifest(runtime)
        .await
        .find("shell/demo/demo")
        .unwrap()
        .clone()
}

fn external_demo_snapshot(script: &[u8]) -> PresetSnapshot {
    const DEMO_METADATA: &[u8] = b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n[files.permissions]\nschema_version = 1\n";
    PresetSnapshot::builder(PresetSourceKind::External)
        .file("shell/demo/shine.toml", DEMO_METADATA.to_vec())
        .file("shell/demo/demo.sh", script.to_vec())
        .build()
}

fn external_demo_runtime(script: &[u8]) -> CoreRuntime<InMemoryHost> {
    let runtime = external_shell_runtime(external_demo_snapshot(script));
    for (path, bytes) in runtime.presets().files() {
        runtime
            .host()
            .put_file(runtime.context().presets_dir.join(path), bytes.clone());
    }
    runtime
}

fn shell_journal_path(runtime: &CoreRuntime<InMemoryHost>) -> PathBuf {
    runtime
        .context()
        .shine_dir
        .join(SHELL_OPERATION_JOURNAL_FILE)
}

#[tokio::test]
async fn mirror_blocks_launcher_redirect_during_lock_wait() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(request.clone()).await.unwrap())
            .unwrap();
    let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
    let pending = runtime.install_shells_approved(request, &approval);
    tokio::pin!(pending);
    assert!(
        crate::runtime::tests::poll_once(pending.as_mut())
            .await
            .is_pending()
    );
    let mirror = runtime.context().shine_dir.join("overlay/sub");
    runtime.host().create_dir_all(&mirror).await.unwrap();
    runtime
        .host()
        .symlink(&mirror, &runtime.context().bin_dir)
        .await
        .unwrap();
    let start = runtime.host().operations().len();
    drop(guard);
    assert!(pending.await.is_err());
    assert_only_reads_and_locks(&runtime.host().operations()[start..]);
    assert!(
        runtime
            .host()
            .read(&shell_journal_path(&runtime))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn mirror_blocks_shell_launcher_before_locks_and_on_recovery() {
    for interrupted in [false, true] {
        let runtime = runtime(shell_launcher_snapshot());
        let request = shell_install_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let original = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let journal = shell_journal_path(&runtime);
        let recovery = if interrupted {
            install_with_failing_receipt(&runtime, request.clone(), &original).await;
            Some((
                PlanApprovalV1::for_reviewed_plan(
                    &runtime.plan_shell_operation_recovery().await.unwrap(),
                )
                .unwrap(),
                runtime.host().read(&journal).await.unwrap(),
            ))
        } else {
            None
        };
        let mirror = runtime.context().shine_dir.join("overlay/sub");
        runtime.host().create_dir_all(&mirror).await.unwrap();
        runtime
            .host()
            .symlink(&mirror, &runtime.context().bin_dir)
            .await
            .unwrap();
        let start = runtime.host().operations().len();
        if let Some((approval, evidence)) = recovery {
            assert!(
                !runtime
                    .plan_shell_operation_recovery()
                    .await
                    .is_ok_and(|p| p.is_ready())
            );
            assert!(
                runtime
                    .recover_shell_operation_approved(&approval)
                    .await
                    .is_err()
            );
            assert_eq!(runtime.host().read(&journal).await.unwrap(), evidence);
        } else {
            assert!(
                !runtime
                    .plan_shells(request.clone())
                    .await
                    .is_ok_and(|p| p.is_ready())
            );
            assert!(
                runtime
                    .install_shells_approved(request, &original)
                    .await
                    .is_err()
            );
        }
        assert!(only_reads(&runtime.host().operations()[start..]));
    }
}

#[tokio::test]
async fn mixed_shell_actions_keep_journal_order_and_recover_each_interrupted_prefix() {
    #[derive(serde::Deserialize)]
    struct Journal {
        action_ir: ActionIrV1,
        applied: Vec<String>,
    }

    // Interrupt the progress save after cache, rendered output, profile, or launcher apply.
    // The failed save leaves the last mutation ahead of its durable applied marker.
    for recorded_actions in 0..4 {
        let runtime = runtime(transformed_shell_snapshot(
            b"#!/bin/sh\necho paired-payload\n",
        ));
        let user_profile = runtime.context().shell_config_paths[0].clone();
        runtime.host().put_file_with_mode(
            &user_profile,
            b"# user-owned profile\n".to_vec(),
            0o100640,
        );
        let request = shell_install_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let journal_path = shell_journal_path(&runtime);
        runtime
            .host()
            .fail_write_after(&journal_path, recorded_actions + 1);
        assert!(
            runtime
                .install_shells_approved(request.clone(), &approval)
                .await
                .is_err()
        );

        let bytes = runtime.host().read(&journal_path).await.unwrap();
        let journal: Journal = toml::from_slice(&bytes).unwrap();
        let actions = &journal.action_ir.actions;
        assert_eq!(actions.len(), 4);
        assert!(matches!(
            actions[0].kind,
            ActionKindV1::ReplaceShellCache { .. }
        ));
        assert!(matches!(
            actions[1].kind,
            ActionKindV1::ReplaceShellRenderedFile { .. }
        ));
        let ActionKindV1::ReconcileShellProfile {
            files: profile_files,
            ..
        } = &actions[2].kind
        else {
            panic!("profile must follow its cache and rendered output");
        };
        let ActionKindV1::CreateShellLauncher { resources, .. } = &actions[3].kind else {
            panic!("launcher must follow shared resource preparation");
        };
        assert_eq!(
            journal.applied,
            actions[..recorded_actions]
                .iter()
                .map(|action| action.action_id.clone())
                .collect::<Vec<_>>()
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("paired-payload"));
        if recorded_actions >= 2 {
            for file in profile_files {
                let desired = file.desired.as_ref().expect("installation writes profiles");
                let actual = runtime.host().read(&file.destination).await.unwrap();
                assert_eq!(crate::install::hash_content(&actual), desired.content_hash);
                if let Some(mode) = desired.unix_mode {
                    let actual = runtime.host().metadata(&file.destination).await.unwrap();
                    assert_eq!(
                        actual.unix_mode.map(|mode| mode & 0o7777),
                        Some(mode & 0o7777)
                    );
                }
            }
        }

        let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
        let rendered = runtime
            .context()
            .shine_dir
            .join("rendered/shell/demo/demo.sh");
        assert_eq!(
            runtime.host().read(&source).await.unwrap(),
            b"#!/bin/sh\necho paired-payload\n"
        );
        assert_eq!(
            runtime.host().metadata(&rendered).await.is_ok(),
            recorded_actions >= 1
        );
        for resource in resources {
            assert_eq!(
                runtime
                    .host()
                    .metadata(resource.destination())
                    .await
                    .is_ok(),
                recorded_actions >= 3
            );
        }
        let operations = runtime.host().operations();
        let first_journal = operations
            .iter()
            .position(|op| matches!(op, HostOperation::Write(path) if path == &journal_path))
            .unwrap();
        let first_payload = operations
            .iter()
            .position(|op| matches!(op, HostOperation::Write(path) if path == &source))
            .unwrap();
        assert!(first_journal < first_payload);

        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready(), "{recovery:?}");
        approve_and_recover_shell(&runtime, &recovery).await;
        for path in [&source, &rendered, &journal_path] {
            assert!(runtime.host().metadata(path).await.is_err());
        }
        for resource in resources {
            assert!(
                runtime
                    .host()
                    .metadata(resource.destination())
                    .await
                    .is_err()
            );
        }
        for file in profile_files {
            if file.destination == user_profile {
                assert!(file.previous.is_some());
                assert_eq!(
                    runtime.host().read(&file.destination).await.unwrap(),
                    b"# user-owned profile\n"
                );
                assert_eq!(
                    runtime
                        .host()
                        .metadata(&file.destination)
                        .await
                        .unwrap()
                        .unix_mode,
                    Some(0o100640)
                );
            } else {
                assert!(file.previous.is_none());
                assert!(runtime.host().metadata(&file.destination).await.is_err());
            }
        }
        assert!(shell_manifest(&runtime).await.entries.is_empty());

        let retry = runtime.plan_shells(request.clone()).await.unwrap();
        approve_and_install_shell(&runtime, request, &retry).await;
        assert_eq!(
            runtime.host().read(&rendered).await.unwrap(),
            b"#!/bin/sh\necho paired-payload\n"
        );
        assert!(runtime.host().metadata(&journal_path).await.is_err());
        assert!(has_demo_receipt(&runtime).await);
    }
}

#[tokio::test]
async fn cache_replacement_recovers_partial_writes_with_mixed_previous_files() {
    #[derive(serde::Deserialize)]
    struct Journal {
        action_ir: ActionIrV1,
    }

    for failed_index in 0..2 {
        let runtime = runtime(shell_launcher_snapshot());
        let host = runtime.host();
        let cache = runtime.context().presets_dir.join("shell/demo");
        let paths = [cache.join("demo.sh"), cache.join("shine.toml")];
        let old_bytes = b"#!/bin/sh\necho previous\n";
        host.put_file_with_mode(&paths[0], old_bytes.to_vec(), 0o100640);
        let category = runtime.shell_categories(Some("demo")).unwrap().remove(0);
        let mut receipt = runtime
            .desired_shell_manifest_entry(&category, &category.files[0])
            .unwrap();
        receipt.content_hash = crate::install::hash_content(old_bytes);
        let mut manifest = ShellManifest::default();
        manifest.entries.push(receipt);
        host.put_file(
            runtime.context().shine_dir.join("shell-manifest.toml"),
            toml::to_string(&manifest).unwrap().into_bytes(),
        );
        let unrelated = cache.join("user.txt");
        host.put_file(&unrelated, b"keep".to_vec());
        let request = ShellPlanRequest {
            force: true,
            ..shell_install_request()
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        host.fail_write_after(&paths[failed_index], 0);
        let error = runtime
            .install_shells_approved(request.clone(), &approval)
            .await
            .err()
            .expect("cache replacement must stop at the injected write failure");
        assert!(format!("{error:#}").contains("injected in-memory write failure"));
        let journal_path = shell_journal_path(&runtime);
        let journal_bytes = host.read(&journal_path).await.unwrap();
        let journal: Journal = toml::from_slice(&journal_bytes).unwrap();
        let ActionKindV1::ReplaceShellCache { files, .. } = &journal.action_ir.actions[0].kind
        else {
            panic!("cache replacement must be the first journaled action");
        };
        assert_eq!(
            files
                .iter()
                .map(|file| &file.destination)
                .collect::<Vec<_>>(),
            paths.iter().collect::<Vec<_>>()
        );
        let previous = files[0].previous.as_ref().unwrap();
        assert_eq!(
            previous.content_hash,
            crate::install::hash_content(old_bytes)
        );
        assert!(files[1].previous.is_none());
        assert_eq!(host.read(&files[0].rollback).await.unwrap(), old_bytes);
        assert!(host.metadata(&paths[failed_index]).await.is_err());
        if failed_index == 1 {
            assert_eq!(
                crate::install::hash_content(&host.read(&paths[0]).await.unwrap()),
                files[0].desired.content_hash
            );
            if let Some(mode) = files[0].desired.unix_mode {
                assert_eq!(
                    host.metadata(&paths[0]).await.unwrap().unix_mode.unwrap() & 0o7777,
                    mode & 0o7777
                );
            }
        }
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
        host.put_file(&paths[failed_index], b"user edit".to_vec());
        assert!(
            runtime
                .recover_shell_operation_approved(&approval)
                .await
                .is_err()
        );
        assert_eq!(host.read(&paths[failed_index]).await.unwrap(), b"user edit");
        assert_eq!(host.read(&journal_path).await.unwrap(), journal_bytes);
        host.remove_file(&paths[failed_index]).await.unwrap();
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        approve_and_recover_shell(&runtime, &recovery).await;
        assert_eq!(host.read(&paths[0]).await.unwrap(), old_bytes);
        assert_eq!(
            host.metadata(&paths[0]).await.unwrap().unix_mode,
            Some(0o100640)
        );
        assert!(host.metadata(&paths[1]).await.is_err());
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        approve_and_install_shell(&runtime, request, &plan).await;
        for file in files {
            assert_eq!(
                crate::install::hash_content(&host.read(&file.destination).await.unwrap()),
                file.desired.content_hash
            );
            if let Some(mode) = file.desired.unix_mode {
                assert_eq!(
                    host.metadata(&file.destination)
                        .await
                        .unwrap()
                        .unix_mode
                        .unwrap()
                        & 0o7777,
                    mode & 0o7777
                );
            }
            assert!(host.metadata(&file.rollback).await.is_err());
        }
        assert!(host.metadata(&journal_path).await.is_err());
        assert_eq!(host.read(&unrelated).await.unwrap(), b"keep");
    }
}

#[tokio::test]
async fn cache_removal_recovers_partial_rename_and_preserves_changed_files() {
    #[derive(serde::Deserialize)]
    struct Journal {
        action_ir: ActionIrV1,
    }

    for failed_index in 0..2 {
        // Two receipt-bound scripts exercise interruption after the first
        // rename without treating unreceipted category metadata as disposable.
        let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("shell/demo/shine.toml", b"[[files]]\nsource='one.sh'\ntarget='one'\n[files.permissions]\nschema_version=1\n[[files]]\nsource='two.sh'\ntarget='two'\n[files.permissions]\nschema_version=1\n".to_vec())
            .file("shell/demo/one.sh", b"one".to_vec())
            .file("shell/demo/two.sh", b"two".to_vec())
            .build());
        let mut install = shell_install_request();
        install.target = Some("demo".into());
        let plan = runtime.plan_shells(install.clone()).await.unwrap();
        approve_and_install_shell(&runtime, install, &plan).await;
        let host = runtime.host();
        let cache = runtime.context().presets_dir.join("shell/demo");
        let paths = [cache.join("one.sh"), cache.join("two.sh")];
        let mut original = Vec::new();
        for path in &paths {
            original.push((
                host.read(path).await.unwrap(),
                host.metadata(path).await.unwrap().unix_mode.unwrap(),
            ));
        }
        let manifest_path = runtime.context().shine_dir.join("shell-manifest.toml");
        let manifest = host.read(&manifest_path).await.unwrap();
        let unrelated = runtime.context().presets_dir.join("shell/other/keep.txt");
        host.put_file(&unrelated, b"keep".to_vec());
        let mut request = shell_uninstall_request();
        request.target = Some("demo".into());
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        host.fail_rename_after(
            &paths[failed_index],
            crate::action::managed_file_rollback_path(&paths[failed_index]),
            0,
        );
        let error = runtime
            .uninstall_shells_approved(request.clone(), &approval)
            .await
            .err()
            .expect("cache removal must stop at the injected failure");
        assert!(format!("{error:#}").contains("injected in-memory rename failure"));
        let journal_path = shell_journal_path(&runtime);
        let journal_bytes = host.read(&journal_path).await.unwrap();
        let journal: Journal = toml::from_slice(&journal_bytes).unwrap();
        let files = journal
            .action_ir
            .actions
            .iter()
            .find_map(|action| match &action.kind {
                ActionKindV1::RemoveShellCache { files, .. } => Some(files),
                _ => None,
            })
            .expect("cache removal must remain journaled");
        assert_eq!(
            files
                .iter()
                .map(|file| &file.destination)
                .collect::<Vec<_>>(),
            paths.iter().collect::<Vec<_>>()
        );
        for (index, file) in files.iter().enumerate() {
            assert_eq!(
                file.previous.content_hash,
                crate::install::hash_content(&original[index].0)
            );
            assert_eq!(file.previous.unix_mode, Some(original[index].1));
            assert_eq!(
                host.metadata(&file.destination).await.is_err(),
                index < failed_index
            );
            assert_eq!(
                host.metadata(&file.rollback).await.is_ok(),
                index < failed_index
            );
        }

        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready());
        let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
        host.put_file_with_mode(
            &paths[failed_index],
            b"user change".to_vec(),
            original[failed_index].1,
        );
        assert!(
            !runtime
                .plan_shell_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        assert!(
            runtime
                .recover_shell_operation_approved(&approval)
                .await
                .is_err()
        );
        assert_eq!(
            host.read(&paths[failed_index]).await.unwrap(),
            b"user change"
        );
        assert_eq!(host.read(&journal_path).await.unwrap(), journal_bytes);
        host.put_file_with_mode(
            &paths[failed_index],
            original[failed_index].0.clone(),
            original[failed_index].1,
        );

        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        approve_and_recover_shell(&runtime, &recovery).await;
        for (index, file) in files.iter().enumerate() {
            assert_eq!(
                host.read(&file.destination).await.unwrap(),
                original[index].0
            );
            assert_eq!(
                host.metadata(&file.destination).await.unwrap().unix_mode,
                Some(original[index].1)
            );
            assert!(host.metadata(&file.rollback).await.is_err());
        }
        assert_eq!(host.read(&manifest_path).await.unwrap(), manifest);
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        approve_and_uninstall_shell(&runtime, request, &plan).await;
        for file in files {
            assert!(host.metadata(&file.destination).await.is_err());
            assert!(host.metadata(&file.rollback).await.is_err());
        }
        assert!(host.metadata(&journal_path).await.is_err());
        assert_eq!(host.read(&unrelated).await.unwrap(), b"keep");
    }
}

#[tokio::test]
async fn embedded_shell_cache_receipt_failure_removes_created_files_on_recovery() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, request, &approval).await;
    // A failed journal read must not be attributed to a missing preset source.
    runtime.host().fail_next_read(&shell_journal_path(&runtime));
    assert_eq!(
        recovery_checks(&runtime).await.shell,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::Evidence,
        }
    );
    assert_eq!(
        recovery_checks(&runtime).await.shell,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::PresetSource,
        }
    );
    let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
    assert_eq!(
        runtime.host().read(&source).await.unwrap(),
        b"#!/bin/sh\necho demo\n"
    );
    let previous = runtime.plan_shell_operation_recovery().await.unwrap();
    let previous_approval = PlanApprovalV1::for_reviewed_plan(&previous).unwrap();
    let legacy = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "shell/demo/shine.toml",
            b"[[files]]\nsource='demo.sh'\ntarget='demo'\nenv=['TOKEN']\n".to_vec(),
        )
        .file("shell/demo/demo.sh", b"#!/bin/sh\necho demo\n".to_vec())
        .build();
    let runtime = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), legacy);
    assert!(runtime.shell_categories(Some("demo")).is_err());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(previous_approval.validate(&recovery).is_err());
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_cache");
    frontend_recover(
        &runtime,
        crate::frontend::ReviewRequest::ShellRecovery,
        &recovery,
    )
    .await;
    assert!(runtime.host().metadata(&source).await.is_err());
    assert!(!has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn embedded_shell_cache_marker_failure_restores_previous_files_and_receipt() {
    let original = runtime(shell_launcher_snapshot());
    let previous_receipt = install_demo_with_receipt(&original).await;
    let desired = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file(
                "shell/demo/demo.sh",
                b"#!/bin/sh\necho desired\n".to_vec(),
            )
            .build();
    let runtime = CoreRuntime::new(original.host().clone(), original.context().clone(), desired);
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Install,
        target: Some("demo".to_string()),
        force: true,
        purge: false,
        input_versions: PlanningInputVersions::default(),
    };
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_cache_replace_transaction");
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 2);
    runtime
        .install_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell cache receipt marker write should fail");
    let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&source);
    assert_eq!(
        runtime.host().read(&source).await.unwrap(),
        b"#!/bin/sh\necho desired\n"
    );
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"#!/bin/sh\necho demo\n"
    );
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime.host().read(&source).await.unwrap(),
        b"#!/bin/sh\necho demo\n"
    );
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert_eq!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .unwrap(),
        &previous_receipt
    );
}

#[tokio::test]
async fn f18_shell_sync_after_review_preserves_launcher() {
    check_shell_sync_after_review(false).await;
}

#[tokio::test]
async fn f18_shell_sync_after_review_preserves_rendered_output() {
    check_shell_sync_after_review(true).await;
}

async fn check_shell_sync_after_review(rendered: bool) {
    let runtime = runtime(if rendered {
        transformed_shell_snapshot(b"#!/bin/sh\necho first\n")
    } else {
        shell_launcher_snapshot()
    });
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, request, &approval).await;
    let host = runtime.host();
    let path = if rendered {
        runtime
            .context()
            .shine_dir
            .join("rendered/shell/demo/demo.sh")
    } else {
        command_path_for_name(&runtime.context().bin_dir, "demo".as_ref())
    };
    let journal = shell_journal_path(&runtime);
    let evidence = host.read(&journal).await.unwrap();
    let sync = host.defer_file_sync(&path);
    let plan = runtime.plan_shell_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let guard = host.acquire_privileged_operation().await.unwrap();
    let pending = runtime.recover_shell_operation_approved(&approval);
    tokio::pin!(pending);
    assert!(
        crate::runtime::tests::poll_once(pending.as_mut())
            .await
            .is_pending()
    );
    sync(&journal);
    drop(guard);
    let error = pending.await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert!(host.metadata(&path).await.is_ok());
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    let fresh = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &fresh).await;
    assert!(host.metadata(&path).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn rendered_shell_receipt_failure_removes_created_output_on_recovery() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho first\n"));
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, request, &approval).await;
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    assert!(runtime.host().metadata(&rendered).await.is_ok());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_rendered_file");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&rendered).await.is_err());
    assert!(!has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn rendered_shell_marker_failure_restores_previous_output_and_receipt() {
    let original = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho previous\n"));
    let previous_receipt = install_demo_with_receipt(&original).await;
    let runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        transformed_shell_snapshot(b"#!/bin/sh\necho desired\n"),
    );
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Upgrade,
        target: Some("demo".to_string()),
        force: false,
        purge: false,
        input_versions: PlanningInputVersions::default(),
    };
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 3);
    runtime
        .upgrade_shells_approved(request, &approval)
        .await
        .err()
        .expect("rendered receipt marker write should fail");
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&rendered);
    assert_eq!(
        runtime.host().read(&rendered).await.unwrap(),
        b"#!/bin/sh\necho desired\n"
    );
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"#!/bin/sh\necho previous\n"
    );
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime.host().read(&rendered).await.unwrap(),
        b"#!/bin/sh\necho previous\n"
    );
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert_eq!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .unwrap(),
        &previous_receipt
    );
}

async fn prepare_rendered_shell_uninstall()
-> (CoreRuntime<InMemoryHost>, ShellPlanRequest, PlanApprovalV1) {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho rendered\n"));
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    (runtime, request, approval_for(&plan))
}

#[tokio::test]
async fn rendered_uninstall_receipt_failure_restores_file_on_recovery() {
    let (runtime, request, approval) = prepare_rendered_shell_uninstall().await;
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&rendered);
    let cache = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let cache_rollback = managed_file_rollback_path(&cache);
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    assert!(runtime.host().metadata(&rendered).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());
    assert!(runtime.host().metadata(&cache).await.is_err());
    assert!(runtime.host().metadata(&cache_rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_rendered_file");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_file_bytes!(runtime.host(), &rendered, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert_file_bytes!(runtime.host(), &cache, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&cache_rollback).await.is_err());
    assert!(has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn rendered_uninstall_recovery_blocks_modified_rollback() {
    let (runtime, request, approval) = prepare_rendered_shell_uninstall().await;
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&rendered);
    runtime
        .host()
        .put_file(&rollback, b"user changed rollback".to_vec());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(!recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_rendered_file_removal_changed");
    assert_file_bytes!(runtime.host(), &rollback, b"user changed rollback");
}

#[tokio::test]
async fn rendered_uninstall_marker_failure_reconstructs_receipt_before_restore() {
    let (runtime, request, approval) = prepare_rendered_shell_uninstall().await;
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 4);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell rendered removal commit marker should fail");
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&rendered);
    assert!(runtime.host().metadata(&rendered).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());
    assert!(!has_demo_receipt(&runtime).await);

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_rendered_file");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_file_bytes!(runtime.host(), &rendered, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert!(has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn profile_only_removal_recovery_requires_empty_manifest_and_exact_identities() {
    let runtime = runtime(shell_launcher_snapshot());
    let config = runtime.context().shell_config_paths[0].clone();
    runtime.host().put_file(&config, b"before\n".to_vec());
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;
    let original_manifest = shell_manifest(&runtime).await;
    let targeted = shell_uninstall_request();
    let plan = runtime.plan_shells(targeted.clone()).await.unwrap();
    approve_and_uninstall_shell(&runtime, targeted, &plan).await;
    let manifest_path = runtime.context().shine_dir.join("shell-manifest.toml");
    let empty_manifest = runtime.host().read(&manifest_path).await.unwrap();
    assert!(shell_manifest(&runtime).await.entries.is_empty());
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    let previous_profile = runtime.host().read(&profile).await.unwrap();
    let mut remove = shell_uninstall_request();
    remove.target = None;
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    assert!(
        plan.steps
            .iter()
            .any(|step| step.target == "shell/profile" && step.action == PlanActionV1::Remove)
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .host()
        .put_file(&profile, b"changed after review".to_vec());
    let stale = runtime
        .uninstall_shells_approved(remove.clone(), &approval)
        .await
        .err()
        .expect("operation must be rejected");
    assert!(stale.is::<crate::plan::PlanApprovalError>(), "{stale:#}");
    assert_eq!(
        runtime.host().read(&manifest_path).await.unwrap(),
        empty_manifest
    );
    runtime.host().put_file(&profile, previous_profile.clone());
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(remove.clone()).await.unwrap())
            .unwrap();
    runtime.host().fail_write_after(&manifest_path, 0);
    runtime
        .uninstall_shells_approved(remove.clone(), &approval)
        .await
        .err()
        .expect("operation must be rejected");
    assert!(runtime.host().read(&profile).await.is_err());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready(), "{recovery:?}");

    let since = runtime.host().operations().len();
    let preview = runtime
        .preview_uninstall_shells(crate::runtime::ShellUninstallRequest {
            target: None,
            purge: true,
            dry_run: true,
        })
        .await
        .err()
        .expect("pending recovery blocks uninstall preview");
    assert!(preview.to_string().contains("recover"));
    let denied = runtime.install_shell_completion(false).await.unwrap_err();
    assert!(denied.to_string().contains("shell recover"), "{denied:#}");
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_eq!(
        runtime
            .plan_shell_operation_recovery()
            .await
            .unwrap()
            .fingerprint()
            .unwrap(),
        recovery.fingerprint().unwrap()
    );

    let (app_file, _) = seed_static_copy_app(&runtime, b"app", None).await;
    let mut app = app_manifest(&runtime).await;
    app.entries[0].destination = crate::action::managed_file_rollback_path(&profile);
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let claimed = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_plan_diagnostic(&claimed, "app_shell_profile_ownership_conflict");
    app.entries[0].destination = app_file;
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let sys_before = runtime.inspect_sys_run_manifest().await.unwrap();
    super::sys::record_sys_file_owner(&runtime, &profile).await;
    let claimed = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_plan_diagnostic(&claimed, "sys_shell_profile_ownership_conflict");
    sys_before
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    original_manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let conflict = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(
        !conflict.is_ready(),
        "profile-only recovery must reject any new command receipt"
    );
    runtime
        .host()
        .put_file(&manifest_path, empty_manifest.clone());
    let rollback = crate::action::managed_file_rollback_path(&profile);
    let rollback_bytes = runtime.host().read(&rollback).await.unwrap();
    runtime
        .host()
        .put_file(&rollback, b"changed rollback".to_vec());
    assert!(
        !runtime
            .plan_shell_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    runtime.host().put_file(&rollback, rollback_bytes);

    // Unrelated startup edits survive sentinel recovery, but invalidate an earlier review.
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
    runtime
        .host()
        .put_file(&config, b"before\nuser after interruption\n".to_vec());
    assert!(
        runtime
            .recover_shell_operation_approved(&approval)
            .await
            .is_err()
    );
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime.host().read(&profile).await.unwrap(),
        previous_profile
    );
    let restored = String::from_utf8(runtime.host().read(&config).await.unwrap()).unwrap();
    assert!(restored.contains("user after interruption"));
    assert!(restored.contains(crate::runtime::profile::SHELL_SENTINEL_START));
    assert_eq!(
        runtime.host().read(&manifest_path).await.unwrap(),
        empty_manifest
    );
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    approve_and_uninstall_shell(&runtime, remove, &plan).await;
    assert!(runtime.host().read(&profile).await.is_err());
}

#[tokio::test]
async fn shell_uninstall_recovers_complete_staged_startup_file() {
    let runtime = runtime(shell_launcher_snapshot());
    let path = runtime.context().shell_config_paths[0].clone();
    runtime
        .host()
        .put_file(&path, b"alias personal=true\n".to_vec());
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;
    let mut before = runtime.host().read(&path).await.unwrap();
    before.extend_from_slice(b"\n# personal tail\r\n");
    runtime
        .host()
        .put_file_with_mode(&path, before.clone(), 0o100640);
    let mut remove = shell_uninstall_request();
    remove.target = None;
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(remove.clone()).await.unwrap())
            .unwrap();
    runtime.host().fail_write_after(&path, 0);
    assert!(
        runtime
            .uninstall_shells_approved(remove, &approval)
            .await
            .is_err()
    );
    assert!(runtime.host().read(&path).await.is_err());
    let backup = crate::action::managed_file_rollback_path(&path);
    assert_eq!(runtime.host().read(&backup).await.unwrap(), before);
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready(), "{recovery:?}");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(runtime.host().read(&path).await.unwrap(), before);
    assert_eq!(
        runtime.host().metadata(&path).await.unwrap().unix_mode,
        Some(0o100640)
    );
    assert!(runtime.host().read(&backup).await.is_err());
}

#[tokio::test]
async fn shell_uninstall_rollback_restores_loader_position_and_exact_bytes() {
    let runtime = runtime(shell_launcher_snapshot());
    let path = runtime.context().shell_config_paths[0].clone();
    runtime.host().put_file(&path, b"# before\r\n".to_vec());
    install_demo_with_receipt(&runtime).await;
    let mut before = runtime.host().read(&path).await.unwrap();
    before.extend_from_slice(b"\r\n# command needing the loader\r\n");
    runtime.host().put_file(&path, before.clone());
    let mut remove = shell_uninstall_request();
    remove.target = None;
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(remove.clone()).await.unwrap())
            .unwrap();
    uninstall_with_failing_receipt(&runtime, remove, &approval).await;
    let detached = runtime.host().read(&path).await.unwrap();
    runtime
        .host()
        .put_file(&path, b"changed on both sides\n".to_vec());
    let ambiguous = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(!ambiguous.is_ready());
    assert!(PlanApprovalV1::for_reviewed_plan(&ambiguous).is_err());
    runtime.host().put_file(&path, detached);
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(runtime.host().read(&path).await.unwrap(), before);
}

async fn interrupted_shell_profile_removal() -> (CoreRuntime<InMemoryHost>, PathBuf) {
    let runtime = runtime(shell_launcher_snapshot());
    let config = runtime.context().shell_config_paths[0].clone();
    runtime.host().put_file(&config, b"before\n".to_vec());
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;
    assert!(
        String::from_utf8(runtime.host().read(&config).await.unwrap())
            .unwrap()
            .contains(crate::runtime::profile::SHELL_SENTINEL_START)
    );

    let mut request = shell_uninstall_request();
    request.target = None;
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.steps.iter().any(|step| {
        step.target == "shell/profile"
            && step
                .diagnostic_codes
                .contains(&"shell_profile_reconcile_transaction".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    runtime
        .host()
        .put_file(&config, b"before\nuser-after-interruption\n".to_vec());
    (runtime, config)
}

#[tokio::test]
async fn f18_shell_profile_rechecks_rollback_after_publication() {
    check_save_during_shell_profile_restore(true).await;
}

#[tokio::test]
async fn f18_shell_profile_preserves_later_save_and_mode() {
    check_save_during_shell_profile_restore(false).await;
}

async fn check_save_during_shell_profile_restore(backup: bool) {
    let (rt, config) = interrupted_shell_profile_removal().await;
    let host = rt.host();
    let rollback = managed_file_rollback_path(&config);
    let edited = if backup { &rollback } else { &config };
    host.set_mode(&config, 0o100600).await.unwrap();
    let plan = rt.plan_shell_operation_recovery().await.unwrap();
    host.save_after_write(&config, edited, b"later save");
    let result = rt
        .recover_shell_operation_approved(&approval_for(&plan))
        .await;
    assert_eq!(host.read(edited).await.unwrap(), b"later save");
    assert_eq!(
        host.metadata(edited).await.unwrap().unix_mode,
        Some(0o100644)
    );
    assert!(result.is_err());
    assert!(host.metadata(&shell_journal_path(&rt)).await.is_ok());
    assert!(host.metadata(&rollback).await.is_ok());
}

#[tokio::test]
async fn f18_shell_first_loader_rollback_restores_absence_only_for_exact_output() {
    for edited in [false, true] {
        let rt = runtime(shell_launcher_snapshot());
        let host = rt.host();
        let path = &rt.context().shell_config_paths[0];
        assert!(host.metadata(path).await.unwrap_err().is_not_found());
        let install = shell_install_request();
        let plan = rt.plan_shells(install.clone()).await.unwrap();
        install_with_failing_receipt(&rt, install, &approval_for(&plan)).await;
        let mut bytes = host.read(path).await.unwrap();
        assert!(bytes.starts_with(b"\n"));
        if edited {
            bytes.extend_from_slice(b"# later edit\n");
            host.put_file(path, bytes);
        }
        let plan = rt.plan_shell_operation_recovery().await.unwrap();
        approve_and_recover_shell(&rt, &plan).await;
        if edited {
            assert_eq!(host.read(path).await.unwrap(), b"\n# later edit\n");
        } else {
            assert!(host.metadata(path).await.unwrap_err().is_not_found());
        }
    }
}

#[tokio::test]
async fn shell_profile_recovery_preserves_unrelated_post_interruption_edits() {
    let (runtime, config) = interrupted_shell_profile_removal().await;
    let journal_text = String::from_utf8(
        runtime
            .host()
            .read(&shell_journal_path(&runtime))
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(
        journal_text.contains("reconcile-shell-profile"),
        "journal: {journal_text}"
    );

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert!(
        recovery.steps.iter().any(|step| {
            step.diagnostic_codes
                .contains(&"shell_recovery_restore_profile".to_string())
        }),
        "recovery diagnostics: {:?}",
        recovery
            .steps
            .iter()
            .flat_map(|step| step.diagnostic_codes.iter())
            .collect::<Vec<_>>()
    );
    let rollback = crate::action::managed_file_rollback_path(&config);
    runtime.host().fail_remove_after(&rollback, 0);
    let error = runtime
        .recover_shell_operation_approved(&approval_for(&recovery))
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("cleaning Shell profile rollback"),
        "{error:#}"
    );
    assert!(runtime.host().read(&rollback).await.is_ok());
    let mut restored_bytes = runtime.host().read(&config).await.unwrap();
    restored_bytes.extend_from_slice(b"# after cleanup failure\n");
    runtime.host().put_file(&config, restored_bytes.clone());
    let retry = runtime.plan_shell_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&retry).unwrap();
    let autosaved = b"before\nuser-after-interruption\n# after cleanup failure\n";
    crate::runtime::tests::assert_save_after_locked_review_stops_recovery(
        runtime.host(),
        &config,
        autosaved,
        &shell_journal_path(&runtime),
        runtime.recover_shell_operation_approved(&approval),
    )
    .await;
    assert!(runtime.host().read(&rollback).await.is_ok());
    let fresh = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(fresh.is_ready() && fresh != retry);
    runtime.host().put_file(&config, restored_bytes.clone());
    let retry = runtime.plan_shell_operation_recovery().await.unwrap();
    let report = approve_and_recover_shell(&runtime, &retry).await;
    assert_eq!(report.summary.committed_cleanup, 0);
    assert!(report.summary.restored_cleanup);
    assert!(report.summary.rolled_back > 0);
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_eq!(runtime.host().read(&config).await.unwrap(), restored_bytes);
    let restored = String::from_utf8(restored_bytes).unwrap();
    assert!(restored.contains("before"));
    assert!(restored.contains("user-after-interruption"));
    assert!(
        restored
            .find(crate::runtime::profile::SHELL_SENTINEL_END)
            .unwrap()
            < restored.find("user-after-interruption").unwrap()
    );
    assert!(restored.contains(crate::runtime::profile::SHELL_SENTINEL_START));
    assert!(restored.contains(crate::runtime::profile::SHELL_SENTINEL_END));
}

#[tokio::test]
async fn live_render_refuses_to_run_while_shell_recovery_is_pending() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho rendered\n"));
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, install, &approval).await;

    let error = runtime
        .render_live_shell("shell/demo/demo")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("requires explicit recovery"));
}

#[cfg(unix)]
#[tokio::test]
async fn stage43_same_receipt_repair_needs_positive_commit_evidence() {
    for committed in [false, true] {
        let runtime = external_demo_runtime(b"#!/bin/sh\n");
        let install = shell_install_request();
        let plan = runtime.plan_shells(install.clone()).await.unwrap();
        approve_and_install_shell(&runtime, install.clone(), &plan).await;
        let manifest = shell_manifest(&runtime).await;
        let host = runtime.host();
        let launcher = runtime.context().bin_dir.join("demo");
        let current = host.read_link(&launcher).await.unwrap();
        let old = runtime.context().presets_dir.join("shell/demo/demo.sh");
        host.remove_file(&launcher).await.unwrap();
        host.symlink(&old, &launcher).await.unwrap();
        let rollback = managed_file_rollback_path(&launcher);
        let journal = shell_journal_path(&runtime);
        let request = ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            ..install
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        if committed {
            host.fail_remove_after(&rollback, 0);
        } else {
            host.fail_write_after(&journal, 2);
        }
        assert!(
            runtime
                .upgrade_shells_approved(request, &approval_for(&plan))
                .await
                .is_err()
        );
        assert_eq!(host.read_link(&launcher).await.unwrap(), current);
        assert_eq!(host.read_link(&rollback).await.unwrap(), old);
        assert_eq!(shell_manifest(&runtime).await, manifest);
        // A launcher-only repair has no App claims to resolve. An unreadable
        // App journal must still leave the independent Shell result visible.
        let app = runtime
            .context()
            .shine_dir
            .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
        host.put_file(&app, b"[broken".to_vec());
        let checks = recovery_checks(&runtime).await;
        assert_eq!(
            checks.app_files,
            RecoveryCheck::Incomplete {
                journal_seen: true,
                reason: RecoveryIssue::Evidence,
            }
        );
        assert_eq!(checks.shell, RecoveryCheck::Ready);
        assert_eq!(host.read(&app).await.unwrap(), b"[broken");
        host.remove_file(&app).await.unwrap();
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready(), "{recovery:?}");
        assert_plan_diagnostic(
            &recovery,
            if committed {
                "shell_recovery_cleanup_launcher_rollback"
            } else {
                "shell_recovery_restore_previous_launcher"
            },
        );
        let report = approve_and_recover_shell(&runtime, &recovery).await;
        assert_eq!(report.rolled_back_actions.len(), 1);
        assert_eq!(report.summary.rolled_back, usize::from(!committed));
        assert_eq!(report.summary.committed_cleanup, usize::from(committed));
        assert_eq!(
            host.read_link(&launcher).await.unwrap(),
            if committed { current } else { old }
        );
        assert_eq!(shell_manifest(&runtime).await, manifest);
        assert!(host.metadata(&rollback).await.is_err());
        assert!(host.metadata(&journal).await.is_err());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn stage43_interrupted_migration_restores_unrecorded_link_and_allows_retry() {
    for fail_at_marker in [false, true] {
        let runtime = external_demo_runtime(b"#!/bin/sh\n");
        let host = runtime.host();
        let launcher = runtime.context().bin_dir.join("demo");
        let old = runtime.context().presets_dir.join("shell/demo/demo.sh");
        let new = runtime
            .context()
            .shine_dir
            .join("installed/shell/demo/demo.sh");
        host.symlink(&old, &launcher).await.unwrap();
        let request = ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            ..shell_install_request()
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let journal = shell_journal_path(&runtime);
        if fail_at_marker {
            host.fail_write_after(&journal, 4);
        } else {
            host.fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
        }
        runtime
            .upgrade_shells_approved(request.clone(), &approval)
            .await
            .err()
            .expect("interruption");
        let rollback = managed_file_rollback_path(&launcher);
        assert_eq!(host.read_link(&launcher).await.unwrap(), new);
        assert_eq!(host.read_link(&rollback).await.unwrap(), old);
        assert_eq!(has_demo_receipt(&runtime).await, fail_at_marker);
        host.remove_file(&launcher).await.unwrap();
        host.put_file(&launcher, b"foreign".to_vec());
        assert!(
            !runtime
                .plan_shell_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        assert_eq!(host.read(&launcher).await.unwrap(), b"foreign");
        host.remove_file(&launcher).await.unwrap();
        host.symlink(&new, &launcher).await.unwrap();
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_launcher");
        approve_and_recover_shell(&runtime, &recovery).await;
        assert_eq!(host.read_link(&launcher).await.unwrap(), old);
        assert!(!has_demo_receipt(&runtime).await);
        for path in [&new, &rollback, &journal] {
            assert!(host.metadata(path).await.is_err());
        }
        let retry = runtime.plan_shells(request.clone()).await.unwrap();
        approve_and_upgrade_shell(&runtime, request, &retry).await;
        assert_eq!(host.read_link(&launcher).await.unwrap(), new);
        assert!(host.metadata(&rollback).await.is_err());
    }
}

#[tokio::test]
async fn external_shell_snapshot_marker_failure_restores_receipts_tree_and_launcher() {
    let script = b"#!/bin/sh\necho external\n";
    let runtime = external_demo_runtime(script);
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 4);
    assert!(
        runtime
            .install_shells_approved(request, &approval)
            .await
            .is_err()
    );

    let destination = runtime.context().shine_dir.join("installed/shell/demo");
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("demo.sh"))
            .await
            .unwrap(),
        script
    );
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&journal).await.is_ok());
    assert!(has_demo_receipt(&runtime).await);

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_snapshot");
    assert_plan_diagnostic(&recovery, "shell_recovery_remove_created_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&destination).await.is_err());
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&journal).await.is_err());
    assert!(!has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn f18_shell_overlapping_removals_review_the_same_manifest() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .file("shell/demo/shine.toml",b"[[files]]\nsource='a.sh'\ntarget='a'\ntransforms=['template']\n[files.permissions]\nschema_version=1\n[[files]]\nsource='b.sh'\ntarget='b'\n[files.permissions]\nschema_version=1\n".to_vec())
        .file("shell/demo/a.sh", b"# first".to_vec())
        .file("shell/demo/b.sh", b"# second".to_vec()).build();
    let rt = external_shell_runtime(snapshot);
    let host = rt.host();
    for (path, bytes) in rt.presets().files() {
        host.put_file(rt.context().presets_dir.join(path), bytes.clone());
    }
    let install = ShellPlanRequest {
        target: Some("demo".into()),
        ..shell_install_request()
    };
    let plan = rt.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&rt, install, &plan).await;
    let before = shell_manifest(&rt).await;
    assert_eq!(before.entries.len(), 2);
    let remove = ShellPlanRequest {
        target: Some("demo".into()),
        ..shell_uninstall_request()
    };
    let plan = rt.plan_shells(remove.clone()).await.unwrap();
    let journal = shell_journal_path(&rt);
    // Prepared, two launchers, one rendered file and one shared snapshot.
    host.fail_write_after(&journal, 5);
    assert!(
        rt.uninstall_shells_approved(remove, &approval_for(&plan))
            .await
            .is_err()
    );
    let empty = shell_manifest(&rt).await;
    assert!(empty.entries.is_empty());
    let mut partial = before.clone();
    partial.entries.truncate(1);
    partial.save(host, &rt.context().shine_dir).await.unwrap();
    assert!(!rt.plan_shell_operation_recovery().await.unwrap().is_ready());
    empty.save(host, &rt.context().shine_dir).await.unwrap();
    let plan = rt.plan_shell_operation_recovery().await.unwrap();
    assert!(plan.is_ready(), "{:?}", plan.steps);
    approve_and_recover_shell(&rt, &plan).await;
    assert_eq!(shell_manifest(&rt).await, before);
    assert!(host.metadata(&journal).await.is_err());
}

#[cfg(unix)]
async fn interrupted_legacy_launcher(
    profile_current: bool,
) -> (CoreRuntime<InMemoryHost>, PathBuf) {
    let runtime = runtime(shell_launcher_snapshot());
    if profile_current {
        let ctx = runtime.context();
        let path = crate::runtime::managed_shell_profile_path(&ctx.shine_dir, ctx.shell);
        let bytes = crate::runtime::profile::managed_profile_snippet(
            ctx.shell,
            &ctx.bin_dir,
            &ctx.home_dir,
            &[],
        );
        runtime.host().put_file(path, bytes.into_bytes());
    }
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
    runtime.host().symlink(&source, &launcher).await.unwrap();
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "shell_legacy_launcher_remove_transaction");
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    (runtime, launcher)
}

#[cfg(unix)]
#[tokio::test]
async fn f18_shell_launcher_read_failure_is_incomplete() {
    let (rt, launcher) = interrupted_legacy_launcher(true).await;
    let rollback = managed_file_rollback_path(&launcher);
    assert_eq!(recovery_checks(&rt).await.shell, RecoveryCheck::Ready);
    rt.host().fail_next_read(&rollback);
    assert_eq!(
        recovery_checks(&rt).await.shell,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::Evidence
        }
    );
    assert_eq!(recovery_checks(&rt).await.shell, RecoveryCheck::Ready);
}

#[tokio::test]
async fn external_shell_snapshot_uninstall_receipt_failure_restores_tree_and_receipt() {
    let script = b"#!/bin/sh\necho external\n";
    let runtime = external_demo_runtime(script);
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;

    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.resource.as_deref() == Some("shared-snapshot")
            && step.action == PlanActionV1::Remove
            && step
                .diagnostic_codes
                .contains(&"shell_snapshot_remove_transaction".to_string())
    }));
    let destination = runtime.context().shine_dir.join("installed/shell/demo");
    let rollback = shell_snapshot_rollback_path(&destination);
    assert_file_permissions(
        &runtime,
        &plan,
        &[
            (FilesystemAccessV1::Remove, &destination),
            (FilesystemAccessV1::Write, &rollback),
            (FilesystemAccessV1::Remove, &rollback),
        ],
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    assert!(runtime.host().metadata(&destination).await.is_err());
    assert_eq!(
        runtime
            .host()
            .read(&rollback.join("demo.sh"))
            .await
            .unwrap(),
        script
    );

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_snapshot");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("demo.sh"))
            .await
            .unwrap(),
        script
    );
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert!(has_demo_receipt(&runtime).await);
}

#[cfg(unix)]
#[tokio::test]
async fn f18_shell_legacy_receipt_conflict_blocks_before_approval() {
    let (rt, _) = interrupted_legacy_launcher(true).await;
    let with_receipt = installed_shell_runtime().await;
    let manifest = shell_manifest(&with_receipt).await;
    manifest
        .save(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    let plan = rt.plan_shell_operation_recovery().await.unwrap();
    assert!(!plan.is_ready());
    assert_eq!(recovery_checks(&rt).await.shell, RecoveryCheck::Blocked);
    assert_eq!(shell_manifest(&rt).await, manifest);
    ShellManifest::default()
        .save(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    let fresh = rt.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&rt, &fresh).await;
}

async fn snapshot_upgrade_fixture(
    previous_script: &[u8],
    desired_script: &[u8],
) -> (
    CoreRuntime<InMemoryHost>,
    ShellManifestEntry,
    ShellPlanRequest,
    PlanApprovalV1,
) {
    let original = external_demo_runtime(previous_script);
    let previous_receipt = install_demo_with_receipt(&original).await;

    let desired_snapshot = external_demo_snapshot(desired_script);
    let mut runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        desired_snapshot,
    );
    trust_current_external_shell(&mut runtime);
    runtime.host().put_file(
        runtime.context().presets_dir.join("shell/demo/demo.sh"),
        desired_script.to_vec(),
    );
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Upgrade,
        target: Some("demo".to_string()),
        force: false,
        purge: false,
        input_versions: PlanningInputVersions::default(),
    };
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();

    (runtime, previous_receipt, request, approval)
}

#[tokio::test]
async fn f18_shell_snapshot_retry_omits_already_removed_stage_permission() {
    let (rt, _, request, approval) = snapshot_upgrade_fixture(b"# old", b"# new").await;
    let host = rt.host();
    let destination = rt.context().shine_dir.join("installed/shell/demo");
    let stage = crate::action::shell_snapshot_stage_path(&destination);
    let rollback = shell_snapshot_rollback_path(&destination);
    host.fail_rename_after(&stage, &destination, 0);
    assert!(
        rt.upgrade_shells_approved(request, &approval)
            .await
            .is_err()
    );
    let first = rt.plan_shell_operation_recovery().await.unwrap();
    assert_file_permissions(&rt, &first, &[(FilesystemAccessV1::Remove, &stage)]);
    host.fail_rename_after(&rollback, &destination, 0);
    rt.recover_shell_operation_approved(&approval_for(&first))
        .await
        .unwrap_err();
    assert!(host.metadata(&stage).await.unwrap_err().is_not_found());
    assert_eq!(
        host.read(&rollback.join("demo.sh")).await.unwrap(),
        b"# old"
    );
    let retry = rt.plan_shell_operation_recovery().await.unwrap();
    assert_file_permissions(
        &rt,
        &retry,
        &[
            (FilesystemAccessV1::Write, &destination),
            (FilesystemAccessV1::Remove, &rollback),
        ],
    );
    assert!(
        !retry
            .permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Remove,
                path: review_path(rt.context(), &stage),
            })
    );
    approve_and_recover_shell(&rt, &retry).await;
    assert_eq!(
        host.read(&destination.join("demo.sh")).await.unwrap(),
        b"# old"
    );
    assert!(
        host.metadata(&shell_journal_path(&rt))
            .await
            .unwrap_err()
            .is_not_found()
    );
}

#[tokio::test]
async fn f18_shell_stage_observation_failure_cannot_leave_an_orphan() {
    let (rt, _, request, approval) = snapshot_upgrade_fixture(b"# old", b"# new").await;
    let host = rt.host();
    let destination = rt.context().shine_dir.join("installed/shell/demo");
    let stage = crate::action::shell_snapshot_stage_path(&destination);
    let journal = shell_journal_path(&rt);
    host.fail_rename_after(&stage, &destination, 0);
    assert!(
        rt.upgrade_shells_approved(request, &approval)
            .await
            .is_err()
    );
    assert!(host.metadata(&stage).await.is_ok());
    // Sweep each stage observation, including the last check before cleanup.
    for count in 0..32 {
        let plan = rt.plan_shell_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        host.fail_metadata_after(&stage, count);
        let result = rt.recover_shell_operation_approved(&approval).await;
        if result.is_ok() {
            assert!(host.read_dir(&stage).await.is_err());
            assert!(host.metadata(&journal).await.is_err());
            assert_eq!(
                host.read(&destination.join("demo.sh")).await.unwrap(),
                b"# old"
            );
            return;
        }
        assert!(host.read(&journal).await.is_ok());
        assert!(host.read_dir(&stage).await.is_ok());
    }
    panic!("snapshot recovery never finished");
}

#[tokio::test]
async fn external_shell_snapshot_upgrade_marker_failure_restores_previous_tree_and_receipt() {
    let previous_script = b"#!/bin/sh\necho previous\n";
    let desired_script = b"#!/bin/sh\necho desired\n";
    let (runtime, previous_receipt, request, approval) =
        snapshot_upgrade_fixture(previous_script, desired_script).await;
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 2);
    assert!(
        runtime
            .upgrade_shells_approved(request, &approval)
            .await
            .is_err()
    );
    let destination = runtime.context().shine_dir.join("installed/shell/demo");
    let rollback = shell_snapshot_rollback_path(&destination);
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("demo.sh"))
            .await
            .unwrap(),
        desired_script
    );
    assert_eq!(
        runtime
            .host()
            .read(&rollback.join("demo.sh"))
            .await
            .unwrap(),
        previous_script
    );

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("demo.sh"))
            .await
            .unwrap(),
        previous_script
    );
    assert!(runtime.host().metadata(&rollback).await.is_err());
    let restored_receipt = shell_manifest(&runtime)
        .await
        .find("shell/demo/demo")
        .unwrap()
        .clone();
    assert_eq!(restored_receipt, previous_receipt);
}

pub(super) async fn interrupted_shell_install() -> CoreRuntime<InMemoryHost> {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    install_with_failing_receipt(&runtime, request, &approval_for(&plan)).await;
    runtime
}

#[tokio::test]
async fn f18_shell_rechecks_journal_bytes_before_recovery() {
    let runtime = interrupted_shell_install().await;
    let journal = shell_journal_path(&runtime);
    let mut edited = runtime.host().read(&journal).await.unwrap();
    edited.extend_from_slice(b"\n# refreshed during review\n");
    let plan = runtime.plan_shell_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let guard = runtime.host().acquire_privileged_operation().await.unwrap();
    let pending = runtime.recover_shell_operation_approved(&approval);
    tokio::pin!(pending);
    assert!(
        crate::runtime::tests::poll_once(pending.as_mut())
            .await
            .is_pending()
    );
    runtime.host().edit_after_next_read(&journal, &edited);
    let since = runtime.host().operations().len();
    drop(guard);
    assert!(pending.await.is_err());
    assert_eq!(runtime.host().read(&journal).await.unwrap(), edited);
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquirePrivilegedOperation
            ))
    );
    let fresh = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &fresh).await;
    assert!(runtime.host().metadata(&journal).await.is_err());
}

#[tokio::test]
async fn shell_receipt_failure_leaves_explicit_recovery_that_removes_unchanged_launcher() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let manifest_path = runtime.context().shine_dir.join("shell-manifest.toml");
    runtime.host().fail_write_after(&manifest_path, 0);

    let error = runtime
        .install_shells_approved(request.clone(), &approval)
        .await
        .err()
        .expect("Shell receipt write should fail");
    assert!(error.to_string().contains("failed to write shell manifest"));
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let journal = shell_journal_path(&runtime);
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().read(&journal).await.is_ok());

    let blocked = runtime.plan_shells(request).await.unwrap();
    assert!(!blocked.is_ready());
    assert!(blocked.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"shell_recovery_required".to_string())
    }));
    let recovery_plan = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::Shell, true).await;
    let report = approve_and_recover_shell(&runtime, &recovery_plan).await;
    assert_eq!(report.rolled_back_actions.len(), 3);
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().read(&journal).await.is_err());
}

#[tokio::test]
async fn shell_recovery_preserves_a_launcher_changed_after_interruption() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, request, &approval).await;
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    runtime
        .host()
        .put_file(&launcher, b"#!/bin/sh\necho user\n".to_vec());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::Shell, false).await;
    assert!(!recovery.is_ready());
    assert!(recovery.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"shell_recovery_launcher_changed".to_string())
    }));
    assert_eq!(
        runtime.host().read(&launcher).await.unwrap(),
        b"#!/bin/sh\necho user\n"
    );
}

#[tokio::test]
async fn shell_recovery_preserves_a_launcher_after_receipt_commit() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_remove_after(&journal, 0);
    let error = runtime
        .install_shells_approved(shell_install_request(), &approval)
        .await
        .err()
        .expect("Shell journal commit should fail");
    assert!(
        error
            .to_string()
            .contains("removing Shell operation journal")
    );

    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_some());
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::Shell, true).await;
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_receipt_already_committed");
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
    crate::runtime::tests::assert_recovery_rechecks_manifest(
        runtime.host(),
        &runtime.context().shine_dir.join("shell-manifest.toml"),
        &journal,
        runtime.recover_shell_operation_approved(&approval),
    )
    .await;
    let fresh = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_ne!(fresh.inputs.state, recovery.inputs.state);
    let report = approve_and_recover_shell(&runtime, &fresh).await;
    assert!(report.rolled_back_actions.is_empty());
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().read(&journal).await.is_err());
}

async fn launcher_update_fixture() -> (CoreRuntime<InMemoryHost>, PathBuf) {
    let original = installed_shell_runtime().await;
    let launcher = command_path_for_name(&original.context().bin_dir, "demo".as_ref());
    let runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        shell_bun_launcher_snapshot(),
    );
    (runtime, launcher)
}

async fn launcher_state(
    runtime: &CoreRuntime<InMemoryHost>,
    path: &std::path::Path,
) -> (crate::runtime::FileKind, Option<PathBuf>, Option<Vec<u8>>) {
    let host = runtime.host();
    (
        host.metadata(path).await.unwrap().kind,
        host.read_link(path).await.ok(),
        host.read(path).await.ok(),
    )
}

#[tokio::test]
async fn f18_migration_observes_launcher_and_rollback_from_one_shell_journal() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    install_with_failing_receipt(&runtime, install, &approval_for(&plan)).await;
    let journal = runtime
        .host()
        .read(&shell_journal_path(&runtime))
        .await
        .unwrap();
    let mut paths = Vec::new();
    crate::runtime::check_migration_journal(SHELL_OPERATION_JOURNAL_FILE, &journal, |path| {
        paths.push(path.to_owned());
        Ok(())
    })
    .unwrap();
    assert!(paths.contains(&launcher));
    assert!(paths.contains(&managed_file_rollback_path(&launcher)));
}

#[tokio::test]
async fn f18_shell_save_between_recovery_moves_preserves_launcher() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let previous = launcher_state(&runtime, &launcher).await;
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    install_with_failing_receipt(&runtime, install, &approval_for(&plan)).await;
    let host = runtime.host();
    let journal = shell_journal_path(&runtime);
    let evidence = host.read(&journal).await.unwrap();
    let plan = runtime.plan_shell_operation_recovery().await.unwrap();
    host.save_after_remove(&launcher, &launcher, b"new save");
    runtime
        .recover_shell_operation_approved(&approval_for(&plan))
        .await
        .unwrap_err();
    assert_eq!(host.read(&launcher).await.unwrap(), b"new save");
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    assert!(
        host.metadata(&managed_file_rollback_path(&launcher))
            .await
            .is_ok()
    );
    host.remove_file(&launcher).await.unwrap();
    let fresh = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &fresh).await;
    assert_eq!(launcher_state(&runtime, &launcher).await, previous);
}

#[tokio::test]
async fn shell_launcher_update_receipt_failure_recovers_previous_resource() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let previous = launcher_state(&runtime, &launcher).await;
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, install, &approval).await;
    let rollback = managed_file_rollback_path(&launcher);
    assert!(runtime.host().metadata(&rollback).await.is_ok());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(launcher_state(&runtime, &launcher).await, previous);
    assert!(runtime.host().metadata(&rollback).await.is_err());
    let manifest = shell_manifest(&runtime).await;
    assert_eq!(manifest.find("shell/demo/demo").unwrap().runtime, "native");
}

#[tokio::test]
async fn shell_launcher_update_write_failure_restores_moved_previous_resource() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let previous = launcher_state(&runtime, &launcher).await;
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().fail_write_after(&launcher, 0);
    runtime
        .install_shells_approved(install, &approval)
        .await
        .err()
        .expect("replacement launcher write should fail");
    let rollback = managed_file_rollback_path(&launcher);
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(launcher_state(&runtime, &launcher).await, previous);
    assert!(runtime.host().metadata(&rollback).await.is_err());
}

#[tokio::test]
async fn shell_launcher_update_rename_failure_recovers_not_started_state() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let previous = launcher_state(&runtime, &launcher).await;
    let rollback = managed_file_rollback_path(&launcher);
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().fail_rename_after(&launcher, &rollback, 0);
    runtime
        .install_shells_approved(install, &approval)
        .await
        .err()
        .expect("moving old launcher should fail");
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&rollback).await.is_err());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_launcher_update_not_started");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(launcher_state(&runtime, &launcher).await, previous);
}

#[tokio::test]
async fn f18_shell_committed_launcher_requires_replacement_after_cleanup() {
    let (rt, path) = launcher_update_fixture().await;
    let install = shell_install_request();
    let plan = rt.plan_shells(install.clone()).await.unwrap();
    let host = rt.host();
    let journal = shell_journal_path(&rt);
    host.fail_remove_after(&journal, 0);
    assert!(
        rt.install_shells_approved(install, &approval_for(&plan))
            .await
            .is_err()
    );
    assert!(
        host.metadata(&managed_file_rollback_path(&path))
            .await
            .is_err()
    );
    let evidence = host.read(&journal).await.unwrap();
    let saved = path.with_extension("saved");
    host.rename(&path, &saved).await.unwrap();
    // Restore the exact launcher after checking both absence and a local replacement.
    assert!(!rt.plan_shell_operation_recovery().await.unwrap().is_ready());
    host.put_file(&path, b"personal launcher".to_vec());
    assert!(!rt.plan_shell_operation_recovery().await.unwrap().is_ready());
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    host.remove_file(&path).await.unwrap();
    host.rename(&saved, &path).await.unwrap();
    let fresh = rt.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&rt, &fresh).await;
}

#[tokio::test]
async fn shell_launcher_update_commit_failure_cleans_only_exact_rollback() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let rollback = managed_file_rollback_path(&launcher);
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().fail_remove_after(&rollback, 0);
    runtime
        .install_shells_approved(install, &approval)
        .await
        .err()
        .expect("rollback cleanup should fail");
    let replacement = runtime.host().read(&launcher).await.unwrap();
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_cleanup_launcher_rollback");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(runtime.host().read(&launcher).await.unwrap(), replacement);
    assert!(runtime.host().metadata(&rollback).await.is_err());
    let manifest = shell_manifest(&runtime).await;
    assert_eq!(manifest.find("shell/demo/demo").unwrap().runtime, "bun");
}

#[tokio::test]
async fn shell_launcher_update_recovery_blocks_modified_replacement() {
    let (runtime, launcher) = launcher_update_fixture().await;
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    install_with_failing_receipt(&runtime, install, &approval).await;
    let rollback = managed_file_rollback_path(&launcher);
    runtime
        .host()
        .put_file(&launcher, b"#!/bin/sh\necho user change\n".to_vec());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(!recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_launcher_update_changed");
    assert_eq!(
        runtime.host().read(&launcher).await.unwrap(),
        b"#!/bin/sh\necho user change\n"
    );
    assert!(runtime.host().metadata(&rollback).await.is_ok());
}

#[tokio::test]
async fn f18_shell_duplicate_receipts_block_only_affected_targets() {
    let rt = installed_shell_runtime().await;
    let host = rt.host();
    let root = &rt.context().shine_dir;
    let request = shell_uninstall_request();
    let plan = rt.plan_shells(request.clone()).await.unwrap();
    uninstall_with_failing_receipt(&rt, request, &approval_for(&plan)).await;
    let mut manifest = shell_manifest(&rt).await;
    let mut duplicate = manifest.find("shell/demo/demo").unwrap().clone();
    duplicate.content_hash = duplicate.content_hash.wrapping_add(1);
    manifest.entries.push(duplicate);
    manifest.save(host, root).await.unwrap();
    let evidence = host.read(&shell_journal_path(&rt)).await.unwrap();
    let path = root.join("shell-manifest.toml");
    let bytes = host.read(&path).await.unwrap();
    let blocked = rt.plan_shell_operation_recovery().await.unwrap();
    assert!(!blocked.is_ready());
    assert!(PlanApprovalV1::for_reviewed_plan(&blocked).is_err());
    assert_eq!(host.read(&path).await.unwrap(), bytes);
    assert_eq!(host.read(&shell_journal_path(&rt)).await.unwrap(), evidence);
    let mut unrelated = manifest.entries.pop().unwrap();
    unrelated.command = "other".into();
    manifest.entries.extend([unrelated.clone(), unrelated]);
    manifest.save(host, root).await.unwrap();
    let fresh = rt.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&rt, &fresh).await;
    assert_eq!(shell_manifest(&rt).await, manifest);
}

#[tokio::test]
async fn shell_launcher_removal_receipt_failure_restores_moved_launcher() {
    let runtime = installed_shell_runtime().await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let rollback = managed_file_rollback_path(&launcher);
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&rollback).await.is_err());
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_shell_launcher_manifest_failure_restores_without_creating_a_receipt() {
    let (runtime, launcher) = interrupted_legacy_launcher(false).await;
    let rollback = managed_file_rollback_path(&launcher);
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_legacy_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert!(!has_demo_receipt(&runtime).await);
}

#[tokio::test]
async fn shell_launcher_removal_marker_failure_reconstructs_receipt_before_restore() {
    let runtime = installed_shell_runtime().await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let rollback = managed_file_rollback_path(&launcher);
    let journal = shell_journal_path(&runtime);
    runtime.host().fail_write_after(&journal, 3);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell receipt commit marker should fail");
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_none());
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_launcher_receipt");
    approve_and_recover_shell(&runtime, &recovery).await;
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_some());
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&rollback).await.is_err());
}

#[tokio::test]
async fn shell_launcher_removal_commit_failure_cleans_only_exact_rollback() {
    let runtime = installed_shell_runtime().await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let rollback = managed_file_rollback_path(&launcher);
    runtime.host().fail_remove_after(&rollback, 0);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell launcher rollback cleanup should fail");
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_none());
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_cleanup_removed_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_err());
    let manifest = shell_manifest(&runtime).await;
    assert!(manifest.find("shell/demo/demo").is_none());
}

#[tokio::test]
async fn shell_launcher_removal_recovery_blocks_modified_rollback_material() {
    let runtime = installed_shell_runtime().await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let rollback = managed_file_rollback_path(&launcher);
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    runtime
        .host()
        .put_file(&rollback, b"user-changed rollback".to_vec());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(!recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_launcher_removal_changed");
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"user-changed rollback"
    );
}

#[cfg(not(unix))]
#[tokio::test]
async fn shell_recovery_removes_a_partial_windows_shim_pair() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let cmd = launcher.with_extension("cmd");
    runtime.host().fail_write_after(&cmd, 0);
    runtime
        .install_shells_approved(request, &approval)
        .await
        .err()
        .expect("second Windows shim write should fail");
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&cmd).await.is_err());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&cmd).await.is_err());
}

#[cfg(not(unix))]
#[tokio::test]
async fn shell_recovery_restores_a_partial_windows_launcher_update() {
    let original = installed_shell_runtime().await;
    let install = shell_install_request();
    let launcher = command_path_for_name(&original.context().bin_dir, "demo".as_ref());
    let cmd = launcher.with_extension("cmd");
    let old_ps1 = original.host().read(&launcher).await.unwrap();
    let old_cmd = original.host().read(&cmd).await.unwrap();
    let runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        shell_bun_launcher_snapshot(),
    );
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().fail_write_after(&cmd, 0);
    runtime
        .install_shells_approved(install, &approval)
        .await
        .err()
        .expect("second replacement shim write should fail");

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(runtime.host().read(&launcher).await.unwrap(), old_ps1);
    assert_eq!(runtime.host().read(&cmd).await.unwrap(), old_cmd);
}

#[cfg(not(unix))]
#[tokio::test]
async fn shell_recovery_restores_a_partial_windows_launcher_removal() {
    let runtime = installed_shell_runtime().await;
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let cmd = launcher.with_extension("cmd");
    let launcher_bytes = runtime.host().read(&launcher).await.unwrap();
    let cmd_bytes = runtime.host().read(&cmd).await.unwrap();
    let cmd_rollback = managed_file_rollback_path(&cmd);
    runtime.host().fail_rename_after(&cmd, &cmd_rollback, 0);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("second Windows launcher move should fail");

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    approve_and_recover_shell(&runtime, &recovery).await;
    assert_eq!(
        runtime.host().read(&launcher).await.unwrap(),
        launcher_bytes
    );
    assert_eq!(runtime.host().read(&cmd).await.unwrap(), cmd_bytes);
    assert!(runtime.host().metadata(&cmd_rollback).await.is_err());
}

#[tokio::test]
async fn partial_shell_removal_recovery_retains_sibling_receipt_cache_and_profile() {
    if !RuntimePlatform::current().is_unix() {
        return;
    }
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "shell/demo/shine.toml",
            b"[[files]]\nsource = 'one.sh'\ntarget = 'one'\nneeds_source = true\n[files.permissions]\nschema_version = 1\n[[files]]\nsource = 'two.sh'\ntarget = 'two'\nneeds_source = true\n[files.permissions]\nschema_version = 1\n".to_vec(),
        )
        .file("shell/demo/one.sh", b"one() { :; }\n".to_vec())
        .file("shell/demo/two.sh", b"two() { :; }\n".to_vec())
        .build();
    let runtime = runtime(snapshot);
    let mut install = shell_install_request();
    install.target = Some("demo".into());
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    approve_and_install_shell(&runtime, install, &plan).await;

    let shine_dir = &runtime.context().shine_dir;
    let manifest_path = shine_dir.join("shell-manifest.toml");
    let before = runtime.host().read(&manifest_path).await.unwrap();
    let profile = crate::runtime::managed_shell_profile_path(shine_dir, runtime.context().shell);
    let profile_before = runtime.host().read(&profile).await.unwrap();
    let one = command_path_for_name(&runtime.context().bin_dir, "one".as_ref());
    let two = command_path_for_name(&runtime.context().bin_dir, "two".as_ref());
    let two_before = runtime.host().read(&two).await.unwrap();
    let cached_two = runtime.context().presets_dir.join("shell/demo/two.sh");
    let cache_before = runtime.host().read(&cached_two).await.unwrap();
    let mut remove = shell_uninstall_request();
    remove.target = Some("demo/one".into());
    remove.purge = true;
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().fail_write_after(&manifest_path, 0);
    assert!(
        runtime
            .uninstall_shells_approved(remove.clone(), &approval)
            .await
            .is_err()
    );
    assert!(runtime.host().metadata(&one).await.is_err());
    assert_eq!(runtime.host().read(&two).await.unwrap(), two_before);
    assert_eq!(
        runtime.host().read(&cached_two).await.unwrap(),
        cache_before
    );
    let interrupted_profile =
        String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
    assert!(interrupted_profile.contains("two()"));
    assert!(!interrupted_profile.contains("one()"));

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&one).await.is_ok());
    assert_eq!(runtime.host().read(&manifest_path).await.unwrap(), before);
    assert_eq!(runtime.host().read(&profile).await.unwrap(), profile_before);

    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    let report = approve_and_uninstall_shell(&runtime, remove, &plan).await;
    assert!(!report.links.removed.is_empty());
    let manifest = ShellManifest::load(runtime.host(), shine_dir)
        .await
        .unwrap();
    assert!(manifest.find("shell/demo/one").is_none());
    assert!(manifest.find("shell/demo/two").is_some());
    assert!(runtime.host().metadata(&one).await.is_err());
    assert_eq!(runtime.host().read(&two).await.unwrap(), two_before);
    assert_eq!(
        runtime.host().read(&cached_two).await.unwrap(),
        cache_before
    );
    assert_eq!(
        runtime.installed_shell_source_commands(None).await.unwrap(),
        ["two"]
    );
    let profile_after = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
    assert!(profile_after.contains("two()"));
    assert!(!profile_after.contains("one()"));
    assert!(
        runtime
            .host()
            .metadata(&shine_dir.join(crate::runtime::SHELL_OPERATION_JOURNAL_FILE))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn shell_cache_purge_checks_other_domains_before_removing_a_receipted_source() {
    let runtime = installed_shell_runtime().await;
    let path = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let original = runtime.host().read(&path).await.unwrap();
    let mut request = shell_uninstall_request();
    request.target = None;
    request.purge = true;
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    seed_static_copy_app(&runtime, b"managed", None).await;
    let mut manifest = app_manifest(&runtime).await;
    manifest.entries[0].destination = path.clone();
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_plan_diagnostic(
        &runtime.plan_shells(request.clone()).await.unwrap(),
        "shell_cache_ownership_conflict",
    );
    assert!(
        runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .is_err()
    );
    assert_eq!(runtime.host().read(&path).await.unwrap(), original);
}

#[tokio::test]
async fn pending_shell_cache_reserves_both_paths_and_rechecks_recovery() {
    let runtime = runtime(shell_launcher_snapshot());
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    install_with_failing_receipt(&runtime, request, &approval_for(&plan)).await;
    let path = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let rollback = crate::action::managed_file_rollback_path(&path);
    let foreign = runtime.foreign_claims_for_app().await.unwrap();
    for file in [&path, &rollback] {
        assert_eq!(
            foreign.conflict(runtime.host(), &[file]).await.unwrap(),
            Some("shell_profile_recovery_required")
        );
    }
    super::sys::record_sys_file_owner(&runtime, &rollback).await;
    let blocked = runtime.plan_shell_operation_recovery().await.unwrap();
    assert_plan_diagnostic(&blocked, "shell_cache_ownership_conflict");
    assert!(!blocked.is_ready());
}

#[tokio::test]
async fn shell_claim_ignores_unrelated_broken_parent_but_checks_same_name() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    install_demo_with_receipt(&runtime).await;
    let dir = runtime.context().home_dir.join("offline");
    runtime.host().symlink(&dir, &dir).await.unwrap();
    seed_static_copy_app(&runtime, b"app", None).await;
    let mut app = app_manifest(&runtime).await;
    let mut request = shell_uninstall_request();
    request.target = None;
    request.purge = true;
    for name in ["other.conf", "demo.sh"] {
        app.entries[0].destination = dir.join(name);
        app.save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let plan = runtime.plan_shells(request.clone()).await;
        if name == "other.conf" {
            assert!(plan.unwrap().is_ready());
            let foreign = runtime.foreign_claims_for_sys().await.unwrap();
            assert!(
                foreign
                    .cache_conflict(runtime.host(), &[], Some(&runtime.context().presets_dir))
                    .await
                    .is_err()
            );
        } else {
            assert!(format!("{:#}", plan.unwrap_err()).contains(name));
        }
    }
}

#[tokio::test]
async fn redirected_rendered_parent_invalidates_install_before_writing() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let outside = runtime.context().home_dir.join("outside");
    runtime
        .host()
        .symlink(&outside, &runtime.context().shine_dir.join("rendered"))
        .await
        .unwrap();
    assert!(runtime.plan_shells(request.clone()).await.is_err());
    assert!(
        runtime
            .install_shells_approved(request, &approval)
            .await
            .is_err()
    );
    assert!(
        runtime
            .host()
            .metadata(&shell_journal_path(&runtime))
            .await
            .is_err()
    );
    assert!(shell_manifest(&runtime).await.entries.is_empty());
}

#[tokio::test]
async fn rendered_recovery_rechecks_rollback_link_after_review() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    install_with_failing_receipt(&runtime, request, &approval_for(&plan)).await;
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
    let dest = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&dest);
    let outside = runtime.context().home_dir.join("outside");
    runtime.host().put_file(&outside, b"personal".to_vec());
    runtime.host().symlink(&outside, &rollback).await.unwrap();
    assert!(
        runtime
            .recover_shell_operation_approved(&approval)
            .await
            .is_err()
    );
    assert_eq!(runtime.host().read(&outside).await.unwrap(), b"personal");
    assert!(runtime.host().metadata(&dest).await.is_ok());
    runtime.host().remove_file(&rollback).await.unwrap();
    approve_and_recover_shell(&runtime, &recovery).await;
}

#[tokio::test]
async fn shell_removal_rejects_outside_or_traversing_rendered_receipts() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    install_demo_with_receipt(&runtime).await;
    let mut manifest = shell_manifest(&runtime).await;
    for relative in ["rendered/other.sh", "rendered/shell/../other.sh"] {
        manifest.entries[0].rendered_path = runtime.context().shine_dir.join(relative);
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        assert!(
            runtime
                .plan_shells(shell_uninstall_request())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn uninstall_reads_foreign_claims_once_per_plan_and_reloads_after_approval() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    // Absent journals only need metadata. Use real pending transactions so
    // the read counts cover decoding both foreign journals on each review.
    let app = super::frontend::interrupted_app_install().await;
    let (sys, _) = super::sys::interrupted_split_dns_install().await;
    for (source, name) in [
        (app, crate::runtime::APP_OPERATION_JOURNAL_FILE),
        (sys, crate::runtime::SYS_OPERATION_JOURNAL_FILE),
    ] {
        let bytes = source
            .host()
            .read(&source.context().shine_dir.join(name))
            .await
            .unwrap();
        runtime
            .host()
            .put_file(runtime.context().shine_dir.join(name), bytes);
    }
    let reads_since = |start: usize| {
        let operations = runtime.host().operations();
        [
            "app-manifest.toml",
            "sys-manifest.toml",
            "app-operation-journal.toml",
            "sys-operation-journal.toml",
        ]
        .map(|name| {
            let path = runtime.context().shine_dir.join(name);
            operations[start..]
                .iter()
                .filter(|op| matches!(op, HostOperation::Read(p) if p == &path))
                .count()
        })
    };
    let mut request = shell_uninstall_request();
    runtime.plan_shells(request.clone()).await.unwrap();
    assert_eq!(reads_since(0), [0; 4]);
    install_demo_with_receipt(&runtime).await;
    request.target = None;
    let start = runtime.host().operations().len();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert_eq!(reads_since(start), [1; 4]);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let cache = runtime.context().presets_dir.join("shell/demo/demo.sh");
    super::sys::record_sys_file_owner(&runtime, &cache).await;
    let start = runtime.host().operations().len();
    assert!(
        runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .is_err()
    );
    assert_eq!(reads_since(start), [1; 4]);
    assert!(runtime.host().metadata(&cache).await.is_ok());
}

#[tokio::test]
async fn current_shell_output_does_not_need_a_rollback_path() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\n"));
    let entry = install_demo_with_receipt(&runtime).await;
    let rollback = managed_file_rollback_path(&entry.rendered_path);
    let outside = runtime.context().home_dir.join("outside");
    runtime.host().symlink(&outside, &rollback).await.unwrap();
    let mut request = shell_install_request();
    request.operation = LifecycleOperation::Upgrade;
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    approve_and_upgrade_shell(&runtime, request.clone(), &plan).await;
    runtime
        .host()
        .put_file(&entry.rendered_path, b"changed".to_vec());
    assert!(runtime.plan_shells(request).await.is_err());
    assert_eq!(
        runtime.host().read(&entry.rendered_path).await.unwrap(),
        b"changed"
    );
}

#[tokio::test]
async fn shell_commands_share_snapshot_inputs_but_not_authorization() {
    use crate::trust::TrustGrantV1;
    use std::sync::Arc;

    let mut rt = changed_shell_tree("demo", false).await;
    let category = rt.shell_categories(Some("demo")).unwrap().remove(0);
    let [a, b] = category.files.as_slice() else {
        panic!("expected two commands in demo");
    };
    let first = rt.desired_shell_manifest_entry(&category, a).unwrap();
    let inventory = rt.shell_snapshot_inventory("demo").unwrap();
    let second = rt.desired_shell_manifest_entry(&category, b).unwrap();
    assert_eq!(first.snapshot_digest, Some(inventory.digest));
    assert_eq!(second.snapshot_digest, first.snapshot_digest);
    assert!(Arc::ptr_eq(
        &inventory,
        &rt.shell_snapshot_inventory("demo").unwrap()
    ));

    let requirement = |runtime: &CoreRuntime<InMemoryHost>| {
        runtime
            .shell_external_code_requirements(&category, a)
            .unwrap()
            .remove(0)
    };
    let original = requirement(&rt);
    rt.context_mut_for_test().trust_grants =
        vec![TrustGrantV1::for_development_requirement(&original).unwrap()];
    assert!(rt.shell_command_trusted(&category, a).unwrap());
    assert!(!rt.shell_command_trusted(&category, b).unwrap());

    let edited = rt
        .presets()
        .with_file_edits([("shell/demo/config.data", Some(&b"new"[..]))])
        .unwrap();
    let fresh = CoreRuntime::new(rt.host().clone(), rt.context().clone(), edited);
    assert_ne!(original.code_digest, requirement(&fresh).code_digest);
    assert!(fresh.shell_command_trusted(&category, a).unwrap());
    assert_eq!(fresh.presets().shell_digest_builds(), 1);
    assert_ne!(
        inventory.digest,
        fresh.shell_snapshot_digest("demo").unwrap()
    );

    let moved = rt.context().home_dir.join("moved");
    rt.context_mut_for_test().development_roots =
        Some([(PresetSourceKind::External, moved)].into());
    assert_eq!(original.code_digest, requirement(&rt).code_digest);
    assert!(!rt.shell_command_trusted(&category, a).unwrap());
    assert_eq!(rt.presets().shell_digest_builds(), 1);
}

#[tokio::test]
async fn shell_snapshot_upgrade_reads_one_inventory_and_observes_later_edits() {
    let runtime = external_demo_runtime(b"#!/bin/sh\n");
    let entry = install_demo_with_receipt(&runtime).await;
    let metadata = entry.source_path.with_file_name("shine.toml");
    assert!(runtime.shell_snapshot_current("demo").await.unwrap());
    let mut request = shell_install_request();
    request.operation = LifecycleOperation::Upgrade;
    let start = runtime.host().operations().len();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_converged_upgrade());
    assert_eq!(
        runtime.host().operations()[start..]
            .iter()
            .filter(|op| matches!(op, HostOperation::Read(p) if p == &metadata))
            .count(),
        1
    );
    #[cfg(unix)]
    {
        runtime.host().set_mode(&metadata, 0o100755).await.unwrap();
        assert!(!runtime.shell_snapshot_current("demo").await.unwrap());
        let changed = runtime.plan_shells(request.clone()).await.unwrap();
        assert_plan_diagnostic(&changed, "shell_snapshot_replace_transaction");
        runtime.host().set_mode(&metadata, 0o100644).await.unwrap();
        assert!(runtime.shell_snapshot_current("demo").await.unwrap());
    }
    runtime
        .host()
        .put_file(&metadata, b"unreviewed edit".to_vec());
    assert!(!runtime.shell_snapshot_current("demo").await.unwrap());
    let changed = runtime.plan_shells(request).await.unwrap();
    assert_plan_diagnostic(&changed, "shell_snapshot_unverified");
}

#[tokio::test]
async fn current_snapshot_edit_during_preparation_cannot_trigger_direct_replacement() {
    let runtime = external_demo_runtime(b"#!/bin/sh\n");
    install_demo_with_receipt(&runtime).await;
    let categories = runtime.shell_categories(Some("demo")).unwrap();
    let source = runtime
        .context()
        .shine_dir
        .join("installed/shell/demo/demo.sh");
    runtime
        .host()
        .edit_after_next_read(&source, b"external edit");
    let start = runtime.host().operations().len();
    let manifest = shell_manifest(&runtime).await;
    assert!(
        runtime
            .prepare_shell_snapshots(&categories, &manifest)
            .await
            .unwrap_err()
            .to_string()
            .contains("unverified Shell snapshot")
    );
    assert!(only_reads(&runtime.host().operations()[start..]));
    assert_eq!(
        runtime.host().read(&source).await.unwrap(),
        b"external edit"
    );
}

#[tokio::test]
async fn historical_shell_snapshot_needs_inventory_proof_before_whole_tree_actions() {
    for (relative, legacy) in [
        ("notes", false),
        ("shine.toml", false),
        ("shine.toml", true),
    ] {
        let runtime = external_demo_runtime(b"#!/bin/sh\n");
        let entry = install_demo_with_receipt(&runtime).await;
        assert!(entry.snapshot_digest.is_some());
        let path = entry.source_path.parent().unwrap().join(relative);
        if legacy {
            let mut manifest = shell_manifest(&runtime).await;
            manifest.entries[0].snapshot_digest = None;
            manifest
                .save(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap();
        } else {
            runtime.host().put_file(&path, b"local".to_vec());
        }
        let before = runtime.host().read(&path).await.unwrap();
        let plan = runtime.plan_shells(shell_install_request()).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "shell_snapshot_unverified");
        let request = shell_uninstall_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert_plan_diagnostic(&plan, "shell_snapshot_unverified");
        approve_and_uninstall_shell(&runtime, request, &plan).await;
        assert_eq!(runtime.host().read(&path).await.unwrap(), before);
        assert!(shell_manifest(&runtime).await.entries.is_empty());
    }
}

#[tokio::test]
async fn historical_shell_equal_helper_stays_unowned_and_edits_block_upgrade() {
    fn snapshot(helper: &[u8]) -> PresetSnapshot {
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource='demo.sh'\n[files.permissions]\nschema_version=1\n".to_vec(),
            )
            .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
            .file("shell/demo/config.data", helper.to_vec())
            .build()
    }
    for preexisting in [false, true] {
        let runtime = runtime(snapshot(b"first"));
        let path = runtime.context().presets_dir.join("shell/demo/config.data");
        if preexisting {
            runtime.host().put_file(&path, b"first".to_vec());
        }
        let receipt = install_demo_with_receipt(&runtime).await;
        assert_eq!(receipt.cache_helpers.contains_key(&path), !preexisting);
        if !preexisting {
            runtime.host().put_file(&path, b"local".to_vec());
        }
        let next = CoreRuntime::new(
            runtime.host().clone(),
            runtime.context().clone(),
            snapshot(b"second"),
        );
        let plan = next
            .plan_shells(ShellPlanRequest {
                operation: LifecycleOperation::Upgrade,
                ..shell_install_request()
            })
            .await
            .unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "shell_cache_unverified");
        assert_eq!(
            runtime.host().read(&path).await.unwrap(),
            if preexisting { b"first" } else { b"local" }
        );
    }
}

#[tokio::test]
async fn historical_shell_matching_snapshot_appearing_after_review_is_not_adopted() {
    let runtime = external_demo_runtime(b"#!/bin/sh\n");
    let manifest = shell_manifest(&runtime).await;
    let categories = runtime.shell_categories(Some("demo")).unwrap();
    let plan = runtime.plan_shells(shell_install_request()).await.unwrap();
    assert!(plan.is_ready());
    for (logical, bytes) in runtime.presets().files() {
        runtime.host().put_file(
            runtime.context().shine_dir.join("installed").join(logical),
            bytes.clone(),
        );
    }
    assert!(runtime.shell_snapshot_current("demo").await.unwrap());
    assert!(
        runtime
            .prepare_shell_snapshots(&categories, &manifest)
            .await
            .is_err()
    );
    assert_eq!(shell_manifest(&runtime).await, manifest);
}

#[tokio::test]
async fn f15_shell_recovery_preserves_newly_selected_external_sources() {
    for snapshot in [false, true] {
        let mut runtime = if snapshot {
            external_demo_runtime(b"#!/bin/sh\n")
        } else {
            runtime(shell_launcher_snapshot())
        };
        let request = shell_install_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        install_with_failing_receipt(&runtime, request, &approval).await;
        let journal = shell_journal_path(&runtime);
        let evidence = runtime.host().read(&journal).await.unwrap();
        let original = runtime.context().clone();
        let source = original
            .shine_dir
            .join(if snapshot { "installed" } else { "presets" });
        let script = source.join("shell/demo/demo.sh");
        let before = runtime.host().read(&script).await.unwrap();
        runtime.context_mut_for_test().is_external_presets = true;
        runtime.context_mut_for_test().presets_dir = source;
        assert!(
            runtime.plan_shell_operation_recovery().await.is_err(),
            "snapshot={snapshot}"
        );
        assert_eq!(runtime.host().read(&script).await.unwrap(), before);
        assert_eq!(runtime.host().read(&journal).await.unwrap(), evidence);
        *runtime.context_mut_for_test() = original;
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        approve_and_recover_shell(&runtime, &recovery).await;
    }
}

#[tokio::test]
async fn f15_snapshot_inventory_cannot_override_a_conflicting_command_receipt() {
    for changed_path in [false, true] {
        let runtime = external_demo_runtime(b"#!/bin/sh\n");
        let entry = install_demo_with_receipt(&runtime).await;
        let mut manifest = shell_manifest(&runtime).await;
        if changed_path {
            manifest.entries[0].source_path.set_file_name("other.sh");
        } else {
            manifest.entries[0].content_hash ^= 1;
        }
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let request = shell_uninstall_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert_plan_diagnostic(&plan, "shell_snapshot_unverified");
        approve_and_uninstall_shell(&runtime, request, &plan).await;
        assert_eq!(
            runtime.host().read(&entry.source_path).await.unwrap(),
            b"#!/bin/sh\n"
        );
    }
}

#[tokio::test]
async fn stage3_snapshot_helper_update_retains_proof_after_the_selected_command_is_removed() {
    let template = "transforms=['template']\n";
    for (transform, render_change) in [("", false), (template, false), (template, true)] {
        let snapshot = |helper: &[u8]| {
            let metadata = ["a", "b"].map(|name| format!(
            "[[files]]\nsource='{name}.sh'\ntarget='{name}'\n{transform}[files.permissions]\nschema_version=1\n"
        )).concat();
            PresetSnapshot::builder(PresetSourceKind::External)
                .file("shell/demo/shine.toml", metadata.into_bytes())
                .file(
                    "shell/demo/a.sh",
                    if render_change {
                        helper.to_vec()
                    } else {
                        b"# first".to_vec()
                    },
                )
                .file("shell/demo/b.sh", b"# second".to_vec())
                .file("shell/demo/config.data", helper.to_vec())
                .build()
        };
        let original = external_shell_runtime(snapshot(b"first"));
        for (path, bytes) in original.presets().files() {
            original
                .host()
                .put_file(original.context().presets_dir.join(path), bytes.clone());
        }
        let request = ShellPlanRequest {
            target: Some("demo".into()),
            ..shell_install_request()
        };
        let plan = original.plan_shells(request.clone()).await.unwrap();
        approve_and_install_shell(&original, request, &plan).await;
        let initial = shell_manifest(&original).await;
        let mut updated = CoreRuntime::new(
            original.host().clone(),
            original.context().clone(),
            snapshot(b"second"),
        );
        trust_current_external_shell(&mut updated);
        updated.host().put_file(
            updated.context().presets_dir.join("shell/demo/config.data"),
            b"second".to_vec(),
        );
        let rendered = updated.context().shine_dir.join("rendered/shell/demo/a.sh");
        if render_change {
            updated.host().put_file(
                updated.context().presets_dir.join("shell/demo/a.sh"),
                b"second".to_vec(),
            );
        }
        let upgrade = |target: &str| ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: Some(format!("demo/{target}")),
            ..shell_install_request()
        };
        let request = upgrade("a");
        let plan = updated.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        let journal = shell_journal_path(&updated);
        updated
            .host()
            .fail_write_after(&journal, 2 + usize::from(render_change));
        assert!(
            updated
                .upgrade_shells_approved(request.clone(), &approval_for(&plan))
                .await
                .is_err()
        );
        if render_change {
            assert_eq!(updated.host().read(&rendered).await.unwrap(), b"second");
        }
        let recovery = updated.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready(), "{recovery:?}");
        approve_and_recover_shell(&updated, &recovery).await;
        assert_eq!(shell_manifest(&updated).await, initial);
        if render_change {
            assert_eq!(updated.host().read(&rendered).await.unwrap(), b"first");
        }
        assert_eq!(
            updated
                .host()
                .read(
                    &updated
                        .context()
                        .shine_dir
                        .join("installed/shell/demo/config.data")
                )
                .await
                .unwrap(),
            b"first"
        );
        let plan = updated.plan_shells(request.clone()).await.unwrap();
        approve_and_upgrade_shell(&updated, request, &plan).await;
        let request = ShellPlanRequest {
            target: Some("demo/a".into()),
            ..shell_uninstall_request()
        };
        let plan = updated.plan_shells(request.clone()).await.unwrap();
        approve_and_uninstall_shell(&updated, request, &plan).await;
        let remaining = shell_manifest(&updated).await;
        let mut expected = initial.find("shell/demo/b").unwrap().clone();
        expected.snapshot_digest = Some(updated.shell_snapshot_digest("demo").unwrap());
        let request = upgrade("b");
        let plan = updated.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        assert_eq!(remaining.find("shell/demo/b"), Some(&expected));
        approve_and_upgrade_shell(&updated, request, &plan).await;
    }
}

async fn updated_shared_shell(change_b: bool) -> CoreRuntime<InMemoryHost> {
    let mut rt = changed_shell_tree("demo", change_b).await;
    trust_current_external_shell(&mut rt);
    rt
}

// Only the original snapshot has been trusted. Optionally install just one consumer.
async fn changed_shell_tree(target: &str, change_b: bool) -> CoreRuntime<InMemoryHost> {
    let snapshot = |updated: bool| {
        let metadata=["a","b"].map(|name| format!(
            "[[files]]\nsource='{name}.sh'\ntarget='{name}'\n[files.permissions]\nschema_version=1\n"
        )).concat();
        PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(
                std::env::temp_dir().join("shine-planner-external-shell-home/external-presets"),
            )
            .file("shell/demo/shine.toml", metadata.into_bytes())
            .file("shell/demo/a.sh", b"first".to_vec())
            .file(
                "shell/demo/b.sh",
                if change_b && updated {
                    b"changed".to_vec()
                } else {
                    b"second".to_vec()
                },
            )
            .file("shell/demo/config.data", vec![updated as u8])
            .build()
    };
    let original = external_shell_runtime(snapshot(false));
    let seed = |rt: &CoreRuntime<InMemoryHost>| {
        for (path, bytes) in rt.presets().files() {
            rt.host()
                .put_file(rt.context().presets_dir.join(path), bytes.clone());
        }
    };
    seed(&original);
    let request = ShellPlanRequest {
        target: Some(target.into()),
        ..shell_install_request()
    };
    let plan = original.plan_shells(request.clone()).await.unwrap();
    approve_and_install_shell(&original, request, &plan).await;
    let updated = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        snapshot(true),
    );
    seed(&updated);
    updated
}

#[cfg(unix)]
#[tokio::test]
async fn stage43_pending_launcher_advances_only_after_exact_sibling_commit() {
    for change in ["failed commit", "digest", "receipt", "launcher"] {
        let rt = updated_shared_shell(false).await;
        let host = rt.host();
        let b = rt.context().bin_dir.join("b");
        let old = rt.context().presets_dir.join("shell/demo/b.sh");
        host.remove_file(&b).await.unwrap();
        host.symlink(&old, &b).await.unwrap();
        let op = LifecycleOperation::Upgrade;
        let mut batch = rt
            .prepare_shell_plan(&shared_request("demo", op))
            .await
            .unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&batch.plan).unwrap();
        let inputs = &mut batch.deployment_inputs;
        let key = "shell/demo/b";
        let original = inputs.launchers[key].receipt.clone().unwrap();
        let request = |name: &str| ShellLifecycleRequest {
            target: Some(format!("demo/{name}")),
            dry_run: false,
            force: true,
        };
        if change == "failed commit" {
            host.fail_write_after(shell_journal_path(&rt), 2);
        }
        let first = rt
            .reconcile_shell_deployment(request("a"), op, &approval, inputs)
            .await;
        if change == "failed commit" {
            assert!(first.is_err());
            assert_eq!(inputs.launchers[key].receipt.as_ref(), Some(&original));
            continue;
        }
        first.unwrap();
        let mut manifest = shell_manifest(&rt).await;
        assert_eq!(inputs.launchers[key].receipt.as_ref(), manifest.find(key));
        let entry = manifest
            .entries
            .iter_mut()
            .find(|e| e.command == "b")
            .unwrap();
        assert_ne!(entry.snapshot_digest, original.snapshot_digest);
        match change {
            "digest" => entry.snapshot_digest = original.snapshot_digest,
            "receipt" => entry.needs_source = true,
            _ => {
                host.remove_file(&b).await.unwrap();
                host.put_file(&b, b"outside edit".to_vec());
            }
        }
        manifest.save(host, &rt.context().shine_dir).await.unwrap();
        let second = rt
            .reconcile_shell_deployment(request("b"), op, &approval, inputs)
            .await;
        assert!(second.is_err(), "{change}");
        assert_eq!(shell_manifest(&rt).await, manifest);
        if change == "launcher" {
            assert_eq!(host.read(&b).await.unwrap(), b"outside edit");
        } else {
            assert_eq!(host.read_link(&b).await.unwrap(), old);
        }
        assert!(host.metadata(&shell_journal_path(&rt)).await.is_err());
    }
}

#[tokio::test]
async fn stage36_changed_sibling_source_requires_category_review() {
    let rt = updated_shared_shell(true).await;
    let before = shell_manifest(&rt).await;
    let request = |target: &str| ShellPlanRequest {
        target: Some(target.into()),
        operation: LifecycleOperation::Upgrade,
        ..shell_install_request()
    };
    let a = request("demo/a");
    let plan = rt.plan_shells(a.clone()).await.unwrap();
    assert!(!plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_snapshot_sibling_source_changed");
    let install = ShellPlanRequest {
        target: Some("demo/a".into()),
        ..shell_install_request()
    };
    let blocked = rt.plan_shells(install).await.unwrap();
    assert!(!blocked.is_ready());
    assert_plan_diagnostic(&blocked, "shell_snapshot_sibling_source_changed");
    assert_eq!(shell_manifest(&rt).await, before);
    let category = request("demo");
    let plan = rt.plan_shells(category.clone()).await.unwrap();
    assert!(plan.is_ready(), "{:?}", plan.steps);
    approve_and_upgrade_shell(&rt, category, &plan).await;
    let after = shell_manifest(&rt).await;
    let b = after.find("shell/demo/b").unwrap();
    assert_eq!(b.content_hash, crate::install::hash_content(b"changed"));
    assert_eq!(
        b.snapshot_digest,
        Some(rt.shell_snapshot_digest("demo").unwrap())
    );
    let remove = ShellPlanRequest {
        target: Some("demo/a".into()),
        ..shell_uninstall_request()
    };
    let plan = rt.plan_shells(remove.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, remove, &plan).await;
    let upgrade = request("demo/b");
    let plan = rt.plan_shells(upgrade.clone()).await.unwrap();
    approve_and_upgrade_shell(&rt, upgrade, &plan).await;
}

#[tokio::test]
async fn stage36_install_binds_shared_receipts_but_not_unrelated_categories() {
    let rt = updated_shared_shell(false).await;
    let request = ShellPlanRequest {
        target: Some("demo/a".into()),
        ..shell_install_request()
    };
    let plan = rt.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let mut manifest = shell_manifest(&rt).await;
    let save = |manifest: &ShellManifest| {
        rt.host().put_file(
            rt.context().shine_dir.join("shell-manifest.toml"),
            toml::to_string(manifest).unwrap().into_bytes(),
        )
    };
    let mut other = manifest.find("shell/demo/b").unwrap().clone();
    other.category = "other".into();
    other.command = "other".into();
    other.source_path = rt
        .context()
        .shine_dir
        .join("installed/shell/other/other.sh");
    manifest.entries.push(other);
    save(&manifest);
    approval
        .validate(&rt.plan_shells(request.clone()).await.unwrap())
        .unwrap();
    let guard = rt.acquire_shell_lifecycle_operation().await.unwrap();
    let pending = rt.install_shells_approved(request.clone(), &approval);
    tokio::pin!(pending);
    assert!(
        crate::runtime::tests::poll_once(pending.as_mut())
            .await
            .is_pending()
    );
    manifest
        .entries
        .iter_mut()
        .find(|e| e.command == "b")
        .unwrap()
        .snapshot_digest = None;
    save(&manifest);
    let start = rt.host().operations().len();
    assert_eq!(
        approval.validate(&rt.plan_shells(request.clone()).await.unwrap()),
        Err(crate::plan::PlanApprovalError::PlanChanged)
    );
    drop(guard);
    let error = pending.await.err().expect("old approval accepted");
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_only_reads_and_locks(&rt.host().operations()[start..]);
    assert_eq!(shell_manifest(&rt).await, manifest);
}

#[cfg(unix)]
#[tokio::test]
async fn stage36_rendered_publication_is_private_and_recoverable() {
    use crate::runtime::RealHost;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let Some(root) = std::env::var_os("SHINE_TEST_RENDER_ROOT") else {
        let home = std::env::temp_dir().join(format!("shine-render-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        let home = home.canonicalize().unwrap();
        let out = Command::new("/bin/sh")
            .args(["-c", r#"umask 022; exec "$@""#, "test"])
            .arg(std::env::current_exe().unwrap())
            .arg("stage36_rendered_publication_is_private_and_recoverable")
            .env("SHINE_TEST_RENDER_ROOT", &home)
            .env("TMPDIR", &home)
            .env("HOME", &home)
            .output()
            .unwrap();
        fs::remove_dir_all(&home).unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        return;
    };
    for executable in [false, true] {
        let home = std::path::PathBuf::from(&root);
        let state = home.join("state");
        let presets = home.join("presets");
        let rendered = state.join("rendered/shell/demo/demo.sh");
        let mut context = RuntimeContext::isolated(
            home.clone(),
            state.clone(),
            presets.clone(),
            state.join("bin"),
            RuntimePlatform::Linux,
        );
        context.shell = crate::runtime::ShellType::Bash;
        context.is_external_presets = true;
        context.external_shell_mode = ExternalShellMode::Snapshot;
        let metadata = b"[[files]]\nsource='demo.sh'\ntarget='demo'\ntransforms=['template']\n[files.permissions]\nschema_version=1\n";
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(presets.clone())
            .file("shell/demo/shine.toml", metadata.to_vec())
            .file_with_executable(
                "shell/demo/demo.sh",
                b"echo @@VALUE@@\n".to_vec(),
                executable,
            )
            .build();
        fs::create_dir_all(presets.join("shell/demo")).unwrap();
        for (path, bytes) in snapshot.files() {
            fs::write(presets.join(path), bytes).unwrap();
        }
        let expected = if executable { 0o700 } else { 0o600 };
        fs::set_permissions(
            presets.join("shell/demo/demo.sh"),
            fs::Permissions::from_mode(expected),
        )
        .unwrap();
        context.env.insert("VALUE".into(), "synthetic".into());
        let mut demo = CoreRuntime::new(InMemoryHost::new(), context, snapshot.clone());
        trust_current_external_shell(&mut demo);
        let rt = CoreRuntime::new(RealHost, demo.context().clone(), snapshot);
        for replace in [false, true] {
            assert!(!rendered.exists());
            if replace {
                fs::create_dir_all(rendered.parent().unwrap()).unwrap();
                fs::write(&rendered, b"previous").unwrap();
                fs::set_permissions(&rendered, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let req = ShellPlanRequest {
                force: true,
                ..shell_install_request()
            };
            let plan = rt.plan_shells(req.clone()).await.unwrap();
            assert!(plan.is_ready(), "{:?}", plan.steps);
            let error = rt
                .install_shells_approved(req, &approval_for(&plan))
                .await
                .err()
                .expect("injected interruption");
            let message = format!("{error:#}");
            assert!(
                message.contains("interrupted rendered publication"),
                "{message}"
            );
            let mode = fs::metadata(&rendered).unwrap().permissions().mode() & 0o777;
            let recovery = rt.plan_shell_operation_recovery().await.unwrap();
            assert!(
                recovery.is_ready()
                    && mode == expected
                    && message.contains(&format!("stage={expected:o}")),
                "{message}, visible={mode:o}, {:?}",
                recovery.steps
            );
            rt.recover_shell_operation_approved(&approval_for(&recovery))
                .await
                .unwrap();
            if replace {
                assert_eq!(fs::read(&rendered).unwrap(), b"previous");
                assert_eq!(
                    fs::metadata(&rendered).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                fs::remove_file(&rendered).unwrap();
            } else {
                assert!(!rendered.exists());
            }
        }
    }
}

fn shared_request(target: &str, operation: LifecycleOperation) -> ShellPlanRequest {
    ShellPlanRequest {
        target: Some(target.into()),
        operation,
        ..shell_install_request()
    }
}

#[tokio::test]
async fn stage37_shared_helper_requires_each_selected_consumer() {
    use crate::plan::{CodeTargetRoleV2::*, CodeTrustStateV2::*};
    for (installed, target) in [("demo/a", "demo/a"), ("demo", "demo/a"), ("demo", "demo")] {
        let mut rt = changed_shell_tree(installed, false).await;
        if installed != target {
            let b = rt
                .external_code_requirements("shell/demo/b")
                .await
                .unwrap()
                .requirements
                .remove(0);
            rt.context_mut_for_test()
                .trust_grants
                .push(crate::trust::TrustGrantV1::for_reviewed_requirement(&b));
        }
        for operation in [LifecycleOperation::Install, LifecycleOperation::Upgrade] {
            let req = shared_request(target, operation);
            let plan = rt.plan_shells(req.clone()).await.unwrap();
            assert!(
                !plan.is_ready(),
                "{installed} {target} {operation:?}: {:?}",
                plan.steps
            );
            assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
            let mut expected = vec![("shell/demo/a", Selected, MissingOrStale)];
            if installed == "demo" {
                expected.push(if installed == target {
                    ("shell/demo/b", Selected, MissingOrStale)
                } else {
                    ("shell/demo/b", SharedResourceAffected, SnapshotTrusted)
                });
            }
            assert_eq!(
                plan.code_boundaries
                    .iter()
                    .map(|b| (b.target.as_str(), b.target_role, b.trust))
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(
                plan.code_boundaries
                    .iter()
                    .all(|b| b.source == CodeSourceV2::ExternalOrOverlay
                        && b.shared_resource.as_deref() == Some("shell/demo/shared-category"))
            );
        }
        trust_current_external_shell(&mut rt);
        let request = shared_request(target, LifecycleOperation::Upgrade);
        let plan = rt.plan_shells(request.clone()).await.unwrap();
        assert!(
            plan.is_ready()
                && plan
                    .code_boundaries
                    .iter()
                    .all(|b| b.trust == SnapshotTrusted)
        );
        assert_eq!(
            plan.code_boundaries.len(),
            if installed == "demo" { 2 } else { 1 }
        );
        assert!(
            !plan
                .filesystem_review
                .iter()
                .any(|g| g.target.starts_with("shell/demo/")
                    && g.purpose == FilesystemPurposeV1::Installation),
            "{:?}",
            plan.filesystem_review
        );
        approve_and_upgrade_shell(&rt, request.clone(), &plan).await;
        rt.context_mut_for_test().trust_grants.clear();
        let converged = rt.plan_shells(request).await.unwrap();
        assert!(converged.is_converged_upgrade(), "{converged:?}");
        assert_eq!(
            shell_manifest(&rt).await.entries.len(),
            plan.code_boundaries.len()
        );
    }
}

#[tokio::test]
async fn stage37_shared_helper_human_review_is_not_automatic_consent() {
    use crate::frontend::{ExecutionOptions, FrontendService, ReviewRequest};
    let rt = changed_shell_tree("demo", false).await;
    let host = rt.host().clone();
    let state = rt.context().shine_dir.clone();
    let req = ReviewRequest::Shell(shared_request("demo", LifecycleOperation::Upgrade));
    let mut frontend = FrontendService::new(rt).into_trusted();
    assert!(
        frontend
            .review(req.clone())
            .await
            .unwrap()
            .approve_for_automation()
            .is_err()
    );
    let review = frontend
        .review_with_code_confirmation(req.clone())
        .await
        .unwrap();
    assert!(review.report().plan.is_ready());
    let boundaries = &review.report().plan.code_boundaries;
    assert_eq!(boundaries.len(), 2);
    assert!(
        boundaries
            .iter()
            .all(|b| b.target_role == CodeTargetRoleV2::Selected
                && b.trust == CodeTrustStateV2::OperationConfirmation)
    );
    assert!(review.approve_for_automation().is_err());
    assert!(
        frontend
            .review(req.clone())
            .await
            .unwrap()
            .approve_after_human_confirmation()
            .is_err()
    );
    let approved = frontend
        .review_with_code_confirmation(req)
        .await
        .unwrap()
        .approve_after_human_confirmation()
        .unwrap();
    frontend
        .apply(
            approved,
            ExecutionOptions::default(),
            &mut crate::runtime::NullObserver,
            &mut Interaction,
            &mut Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        host.read(&state.join("installed/shell/demo/config.data"))
            .await
            .unwrap(),
        vec![1]
    );
    assert!(host.metadata(&state.join("trust.toml")).await.is_err());
}

#[tokio::test]
async fn stage37_interrupted_category_upgrade_requires_receipt_review() {
    let mut rt = updated_shared_shell(true).await;
    let request = shared_request("demo", LifecycleOperation::Upgrade);
    let plan = rt.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let old = shell_manifest(&rt).await;
    rt.host()
        .fail_write_after(rt.context().shine_dir.join("shell-manifest.toml"), 1);
    let err = rt
        .upgrade_shells_approved(request.clone(), &approval)
        .await
        .err()
        .expect("B receipt write interrupted");
    assert!(
        format!("{err:#}").contains("failed to write shell manifest"),
        "{err:#}"
    );
    let partial = shell_manifest(&rt).await;
    assert_eq!(partial.find("shell/demo/b"), old.find("shell/demo/b"));
    assert_eq!(
        partial.find("shell/demo/a").unwrap().snapshot_digest,
        Some(rt.shell_snapshot_digest("demo").unwrap())
    );
    assert!(rt.host().metadata(&shell_journal_path(&rt)).await.is_err());
    let retry = rt.plan_shells(request.clone()).await.unwrap();
    assert!(!retry.is_converged_upgrade(), "{:?}", retry.steps);
    assert!(approval.validate(&retry).is_err());
    let inspected = rt.inspect_shells().await.unwrap();
    assert_eq!(
        inspected
            .iter()
            .find(|row| row.file.command_name == "b")
            .unwrap()
            .status,
        crate::runtime::InspectionFileStatus::UpdateAvail
    );
    rt.context_mut_for_test().trust_grants.clear();
    assert!(!rt.plan_shells(request.clone()).await.unwrap().is_ready());
    trust_current_external_shell(&mut rt);
    approve_and_upgrade_shell(&rt, request, &retry).await;
    let remove = shared_request("demo/a", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(remove.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, remove, &plan).await;
    let b = shared_request("demo/b", LifecycleOperation::Upgrade);
    let plan = rt.plan_shells(b.clone()).await.unwrap();
    assert!(plan.is_converged_upgrade(), "{:?}", plan.steps);
    approve_and_upgrade_shell(&rt, b, &plan).await;
}

#[tokio::test]
async fn stage37_development_grants_follow_the_same_source_but_approval_binds_bytes() {
    let mut rt = changed_shell_tree("demo", false).await;
    let grants = rt
        .external_code_requirements("preset")
        .await
        .unwrap()
        .requirements
        .iter()
        .map(|req| crate::trust::TrustGrantV1::for_development_requirement(req).unwrap())
        .collect();
    rt.context_mut_for_test().trust_grants = grants;
    let req = shared_request("demo/a", LifecycleOperation::Upgrade);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let path = "shell/demo/config.data";
    let edited = rt
        .presets()
        .with_file_edits([(path, Some(&b"more edits"[..]))])
        .unwrap();
    rt.host()
        .put_file(rt.context().presets_dir.join(path), b"more edits".to_vec());
    let fresh = CoreRuntime::new(rt.host().clone(), rt.context().clone(), edited);
    let reviewed = fresh.plan_shells(req.clone()).await.unwrap();
    assert!(
        reviewed.is_ready()
            && reviewed.code_boundaries.len() == 2
            && reviewed
                .code_boundaries
                .iter()
                .all(|b| b.trust == CodeTrustStateV2::DevelopmentTrusted),
        "{reviewed:?}"
    );
    assert!(
        fresh
            .upgrade_shells_approved(req.clone(), &approval)
            .await
            .is_err()
    );
    let helper = fresh
        .context()
        .shine_dir
        .join("installed/shell/demo/config.data");
    assert_eq!(fresh.host().read(&helper).await.unwrap(), [0]);
    approve_and_upgrade_shell(&fresh, req, &reviewed).await;
    assert_eq!(fresh.host().read(&helper).await.unwrap(), b"more edits");
}

async fn mixed_snapshot() -> CoreRuntime<InMemoryHost> {
    let rt = updated_shared_shell(false).await;
    forget_b_receipt(&rt).await;
    rt
}

async fn forget_b_receipt(rt: &CoreRuntime<InMemoryHost>) {
    let mut manifest = shell_manifest(rt).await;
    manifest.entries.retain(|entry| entry.command != "b");
    rt.host().put_file(
        rt.context().shine_dir.join("shell-manifest.toml"),
        toml::to_string(&manifest).unwrap().into_bytes(),
    );
    assert_eq!(legacy_b(rt).await.len(), if cfg!(windows) { 2 } else { 1 });
}

async fn legacy_b(
    rt: &CoreRuntime<InMemoryHost>,
) -> Vec<crate::runtime::launcher::PreparedLauncherResource> {
    crate::runtime::launcher::probe_managed_command_with_host(
        rt.host(),
        &rt.context().bin_dir,
        "b".as_ref(),
        &[rt.context().shine_dir.join("installed/shell/demo")],
    )
    .await
    .unwrap()
    .resources
}

#[tokio::test]
async fn stage38_legacy_consumer_requires_its_own_review() {
    use crate::frontend::{FrontendService, ReviewRequest};
    let mut rt = mixed_snapshot().await;
    rt.context_mut_for_test()
        .trust_grants
        .retain(|g| g.target == "shell/demo/a");
    for operation in [LifecycleOperation::Install, LifecycleOperation::Upgrade] {
        let plan = rt
            .plan_shells(shared_request("demo/a", operation))
            .await
            .unwrap();
        assert!(!plan.is_ready(), "{operation:?} {:?}", plan.steps);
        assert_plan_diagnostic(&plan, "shell_shared_code_target_trust_required");
        assert!(
            plan.code_boundaries
                .iter()
                .any(|b| b.target == "shell/demo/b"
                    && b.target_role == CodeTargetRoleV2::SharedResourceAffected
                    && b.trust == CodeTrustStateV2::MissingOrStale)
        );
    }
    let mut frontend = FrontendService::new(rt).into_trusted();
    let request = ReviewRequest::Shell(shared_request("demo/a", LifecycleOperation::Upgrade));
    assert!(
        frontend
            .review(request.clone())
            .await
            .unwrap()
            .approve_for_automation()
            .is_err()
    );
    let review = frontend
        .review_with_code_confirmation(request.clone())
        .await
        .unwrap();
    assert!(review.report().plan.is_ready());
    assert!(review.approve_for_automation().is_err());
    frontend
        .review_with_code_confirmation(request)
        .await
        .unwrap()
        .approve_after_human_confirmation()
        .unwrap();
}

#[tokio::test]
async fn stage38_legacy_consumer_survives_update_and_removal() {
    let rt = mixed_snapshot().await;
    let before = legacy_b(&rt).await;
    let root = rt.context().shine_dir.join("installed/shell/demo");
    let request = shared_request("demo/a", LifecycleOperation::Upgrade);
    let plan = rt.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready(), "{:?}", plan.steps);
    approve_and_upgrade_shell(&rt, request, &plan).await;
    assert_eq!(
        rt.host().read(&root.join("config.data")).await.unwrap(),
        [1]
    );
    assert_eq!(legacy_b(&rt).await, before);
    assert!(shell_manifest(&rt).await.find("shell/demo/b").is_none());
    let remove = shared_request("demo/a", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(remove.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "shell_snapshot_in_use");
    let report = approve_and_uninstall_shell(&rt, remove, &plan).await;
    assert!(report.lifecycle.outcomes.iter().all(|outcome| {
        !outcome
            .effects
            .contains(&crate::lifecycle::LifecycleEffect::CacheRemoved)
    }));
    assert_eq!(rt.host().read(&root.join("b.sh")).await.unwrap(), b"second");
    assert_eq!(legacy_b(&rt).await, before);
    assert!(shell_manifest(&rt).await.entries.is_empty());
}

#[tokio::test]
async fn stage38_legacy_launcher_changes_invalidate_approval_under_lock() {
    use crate::runtime::FileSystemHost;
    for operation in [LifecycleOperation::Install, LifecycleOperation::Uninstall] {
        #[cfg(unix)]
        let changes = ["appears", "disappears", "changes", "alias", "source"];
        #[cfg(windows)]
        let changes = ["appears", "disappears", "changes"];
        for change in changes {
            let rt = mixed_snapshot().await;
            let launchers = legacy_b(&rt).await;
            let via = rt.context().bin_dir.join("via");
            let root = rt.context().shine_dir.join("installed/shell/demo");
            let redirect = match change {
                "source" => Some(("via", root.join("b.sh"), root.join("a.sh"))),
                "alias" => Some((
                    "via/../demo/b.sh",
                    root,
                    rt.context().presets_dir.join("shell/demo"),
                )),
                _ => None,
            };
            if let Some((target, original, _)) = &redirect {
                rt.host().symlink(original, &via).await.unwrap();
                rt.host()
                    .symlink(Path::new(target), launchers[0].destination())
                    .await
                    .unwrap();
            }
            let erase = || async {
                for r in &launchers {
                    rt.host().remove_file(r.destination()).await.unwrap();
                }
            };
            if change == "appears" {
                erase().await;
            }
            let req = shared_request("demo/a", operation);
            let plan = rt.plan_shells(req.clone()).await.unwrap();
            let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
            let guard = rt.acquire_shell_lifecycle_operation().await.unwrap();
            let pending = async {
                if operation == LifecycleOperation::Install {
                    rt.install_shells_approved(req, &approval).await.map(|_| ())
                } else {
                    rt.uninstall_shells_approved(req, &approval)
                        .await
                        .map(|_| ())
                }
            };
            tokio::pin!(pending);
            assert!(
                crate::runtime::tests::poll_once(pending.as_mut())
                    .await
                    .is_pending()
            );
            if change == "disappears" {
                erase().await;
            } else if let Some((_, _, new)) = redirect {
                // The launcher itself is unchanged.
                rt.host().symlink(&new, &via).await.unwrap();
            } else {
                for r in &launchers {
                    use crate::runtime::launcher::PreparedLauncherResource::*;
                    match r {
                        Symlink {
                            destination,
                            target,
                        } => {
                            let target = if change == "changes" {
                                target.with_file_name("a.sh")
                            } else {
                                target.clone()
                            };
                            rt.host().symlink(&target, destination).await.unwrap();
                        }
                        File {
                            destination, bytes, ..
                        } => {
                            let mut bytes = bytes.clone();
                            if change == "changes" {
                                bytes.push(b'\n');
                            }
                            rt.host().put_file(destination, bytes);
                        }
                    }
                }
            }
            let start = rt.host().operations().len();
            drop(guard);
            let err = pending.await.expect_err("stale approval accepted");
            use crate::plan::PlanApprovalError::{PermissionSetChanged, PlanChanged, PlanNotReady};
            assert!(
                matches!(
                    err.downcast_ref(),
                    Some(PlanChanged | PlanNotReady | PermissionSetChanged)
                ),
                "{operation:?} {change}: {err:#}"
            );
            assert_only_reads_and_locks(&rt.host().operations()[start..]);
        }
    }
}

#[tokio::test]
async fn stage38_unrelated_names_do_not_claim_the_snapshot() {
    let mut rt = mixed_snapshot().await;
    rt.context_mut_for_test()
        .trust_grants
        .retain(|g| g.target == "shell/demo/a");
    let launchers = legacy_b(&rt).await;
    for r in &launchers {
        rt.host().put_file(r.destination(), b"foreign".to_vec());
    }
    let plan = rt
        .plan_shells(shared_request("demo/a", LifecycleOperation::Install))
        .await
        .unwrap();
    assert!(plan.is_ready());
    assert_eq!(plan.code_boundaries.len(), 1);
    let req = shared_request("demo/a", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, req, &plan).await;
    assert!(
        rt.host()
            .metadata(&rt.context().shine_dir.join("installed/shell/demo"))
            .await
            .is_err()
    );
    for r in &launchers {
        assert_eq!(rt.host().read(r.destination()).await.unwrap(), b"foreign");
    }
}

#[cfg(windows)]
#[tokio::test]
async fn stage38_conflicting_windows_companion_protects_the_tree() {
    let rt = mixed_snapshot().await;
    rt.host()
        .put_file(rt.context().bin_dir.join("b.cmd"), b"foreign".to_vec());
    let plan = rt
        .plan_shells(shared_request("demo/a", LifecycleOperation::Install))
        .await
        .unwrap();
    assert!(!plan.is_ready());
    let req = shared_request("demo/a", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, req, &plan).await;
    assert!(
        rt.host()
            .metadata(&rt.context().shine_dir.join("installed/shell/demo/b.sh"))
            .await
            .is_ok()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stage38_relative_snapshot_link_and_external_link_are_distinct() {
    use crate::runtime::FileSystemHost;
    let mut rt = mixed_snapshot().await;
    rt.context_mut_for_test()
        .trust_grants
        .retain(|g| g.target == "shell/demo/a");
    let link = rt.context().bin_dir.join("b");
    let req = shared_request("demo/a", LifecycleOperation::Install);
    rt.host()
        .symlink(Path::new("../installed/shell/demo/b.sh"), &link)
        .await
        .unwrap();
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "shell_shared_code_target_trust_required");
    let outside = rt.context().presets_dir.join("shell/demo/b.sh");
    rt.host().symlink(&outside, &link).await.unwrap();
    let plan = rt.plan_shells(req).await.unwrap();
    assert!(plan.is_ready());
    let req = shared_request("demo", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, req, &plan).await;
    assert_eq!(rt.host().read_link(&link).await.unwrap(), outside);
    assert!(
        rt.host()
            .metadata(&rt.context().shine_dir.join("installed/shell/demo"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn stage38_legacy_source_change_or_missing_declaration_blocks_single_update() {
    let rt = updated_shared_shell(true).await;
    forget_b_receipt(&rt).await;
    let req = shared_request("demo/a", LifecycleOperation::Upgrade);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    assert!(!plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_snapshot_sibling_source_changed");
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .base_root(rt.context().presets_dir.clone())
        .file("shell/demo/a.sh", b"first".to_vec())
        .build();
    let mut rt = CoreRuntime::new(rt.host().clone(), rt.context().clone(), snapshot);
    trust_current_external_shell(&mut rt);
    let plan = rt.plan_shells(req).await.unwrap();
    assert!(!plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_snapshot_contains_missing_preset");
    let remove = shared_request("demo/a", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(remove).await.unwrap();
    assert_plan_diagnostic(&plan, "shell_snapshot_in_use");
}

#[cfg(windows)]
#[tokio::test]
async fn stage38_cmd_only_launcher_cannot_skip_review_on_category_upgrade() {
    use crate::runtime::FileSystemHost;
    let rt = mixed_snapshot().await;
    rt.host()
        .remove_file(&rt.context().bin_dir.join("b.ps1"))
        .await
        .unwrap();
    let plan = rt
        .plan_shells(shared_request("demo", LifecycleOperation::Upgrade))
        .await
        .unwrap();
    assert!(!plan.is_ready(), "{:?}", plan.steps);
}

#[tokio::test]
async fn stage38_explicit_category_removal_releases_both_verified_consumers() {
    let rt = mixed_snapshot().await;
    let req = shared_request("demo", LifecycleOperation::Uninstall);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "shell_legacy_launcher_remove_transaction");
    let b = legacy_b(&rt).await;
    let initial = shell_manifest(&rt).await;
    uninstall_with_failing_receipt(&rt, req.clone(), &approval_for(&plan)).await;
    let recovery = rt.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready(), "{:?}", recovery.steps);
    approve_and_recover_shell(&rt, &recovery).await;
    assert_eq!(legacy_b(&rt).await, b);
    assert_eq!(shell_manifest(&rt).await, initial);
    let plan = rt.plan_shells(req.clone()).await.unwrap();
    approve_and_uninstall_shell(&rt, req, &plan).await;
    for part in b {
        assert!(rt.host().metadata(part.destination()).await.is_err());
    }
    assert!(
        rt.host()
            .metadata(&rt.context().shine_dir.join("installed/shell/demo"))
            .await
            .is_err()
    );
}
