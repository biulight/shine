//! Shell recovery regressions.
use super::*;
use crate::action::ActionKindV1;
use crate::runtime::SHELL_OPERATION_JOURNAL_FILE;

async fn shell_manifest(runtime: &CoreRuntime<InMemoryHost>) -> ShellManifest {
    ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap()
}

fn fail_next_shell_manifest_write(runtime: &CoreRuntime<InMemoryHost>) {
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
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
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();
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
        let approval = PlanApprovalV1::for_reviewed_plan(&retry).unwrap();
        runtime
            .install_shells_approved(request, &approval)
            .await
            .unwrap();
        assert_eq!(
            runtime.host().read(&rendered).await.unwrap(),
            b"#!/bin/sh\necho paired-payload\n"
        );
        assert!(runtime.host().metadata(&journal_path).await.is_err());
        assert!(
            shell_manifest(&runtime)
                .await
                .find("shell/demo/demo")
                .is_some()
        );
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
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        runtime
            .install_shells_approved(request, &approval)
            .await
            .unwrap();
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
        runtime
            .install_shells_approved(install, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap();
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
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .unwrap();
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
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_none()
    );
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
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_none()
    );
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
    runtime.host().put_file(
        runtime.context().presets_dir.join("shell/demo/demo.sh"),
        b"#!/bin/sh\necho desired\n".to_vec(),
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
    runtime.host().fail_write_after(&journal, 2);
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

#[tokio::test]
async fn profile_only_removal_recovery_requires_empty_manifest_and_exact_identities() {
    let runtime = runtime(shell_launcher_snapshot());
    let config = runtime.context().shell_config_paths[0].clone();
    runtime.host().put_file(&config, b"before\n".to_vec());
    let install = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();
    let original_manifest = shell_manifest(&runtime).await;
    let targeted = shell_uninstall_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(targeted.clone()).await.unwrap())
            .unwrap();
    runtime
        .uninstall_shells_approved(targeted, &approval)
        .await
        .unwrap();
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
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ))
    );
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
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(remove.clone()).await.unwrap())
            .unwrap();
    runtime
        .uninstall_shells_approved(remove, &approval)
        .await
        .unwrap();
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
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();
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

#[tokio::test]
async fn shell_profile_recovery_preserves_unrelated_post_interruption_edits() {
    let runtime = runtime(shell_launcher_snapshot());
    let config = runtime.context().shell_config_paths[0].clone();
    runtime.host().put_file(&config, b"before\n".to_vec());
    let install = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();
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
        .recover_shell_operation_approved(&PlanApprovalV1::for_reviewed_plan(&recovery).unwrap())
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
    approve_and_recover_shell(&runtime, &retry).await;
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
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_some()
    );

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_previous_snapshot");
    assert_plan_diagnostic(&recovery, "shell_recovery_remove_created_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&destination).await.is_err());
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&journal).await.is_err());
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_none()
    );
}

#[tokio::test]
async fn external_shell_snapshot_uninstall_receipt_failure_restores_tree_and_receipt() {
    let script = b"#!/bin/sh\necho external\n";
    let runtime = external_demo_runtime(script);
    let install = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();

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
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_some()
    );
}

#[tokio::test]
async fn external_shell_snapshot_upgrade_marker_failure_restores_previous_tree_and_receipt() {
    let previous_script = b"#!/bin/sh\necho previous\n";
    let desired_script = b"#!/bin/sh\necho desired\n";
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
    let report = approve_and_recover_shell(&runtime, &recovery).await;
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
    let runtime = runtime(shell_launcher_snapshot());
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
    runtime.host().symlink(&source, &launcher).await.unwrap();
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_legacy_launcher_remove_transaction");
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let rollback = managed_file_rollback_path(&launcher);
    uninstall_with_failing_receipt(&runtime, request, &approval).await;
    assert!(runtime.host().metadata(&launcher).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_legacy_launcher");
    approve_and_recover_shell(&runtime, &recovery).await;
    assert!(runtime.host().metadata(&launcher).await.is_ok());
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert!(
        shell_manifest(&runtime)
            .await
            .find("shell/demo/demo")
            .is_none()
    );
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
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();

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
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let report = runtime
        .uninstall_shells_approved(remove, &approval)
        .await
        .unwrap();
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
    install_with_failing_receipt(
        &runtime,
        request,
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await;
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
    install_with_failing_receipt(
        &runtime,
        request,
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await;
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
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .upgrade_shells_approved(request.clone(), &approval)
        .await
        .unwrap();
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
    let (transactional, count) = runtime.prepare_shell_snapshots(&categories).await.unwrap();
    assert!(transactional.is_empty());
    assert_eq!(count, 0);
    let (transactional, count) = runtime.prepare_shell_snapshots(&categories).await.unwrap();
    assert!(transactional.contains("demo"));
    assert_eq!(count, 1);
    assert!(
        runtime.host().operations()[start..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    assert_eq!(
        runtime.host().read(&source).await.unwrap(),
        b"external edit"
    );
}
