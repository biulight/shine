//! Shell planning regressions.
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn shell_permission_defaults_expose_unrestricted_command_effects() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\nplatforms = ['unix']\n".to_vec(),
            )
            .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let runtime = runtime(snapshot);
    let request = shell_install_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();

    assert!(plan.is_ready(), "{plan:?}");
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::OpaqueCode {
                scope: OpaqueCodeScopeV1::Unrestricted,
            })
    );

    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .install_shells_approved(request, &approval)
        .await
        .unwrap();
    let uninstall = runtime
        .plan_shells(shell_uninstall_request())
        .await
        .unwrap();
    assert!(uninstall.is_ready(), "{uninstall:?}");
    assert!(
        !uninstall
            .permissions
            .required
            .contains(&PermissionV1::OpaqueCode {
                scope: OpaqueCodeScopeV1::Unrestricted,
            })
    );
}

#[tokio::test]
async fn shell_and_sys_plans_use_only_observation_operations() {
    let platform = RuntimePlatform::current();
    let os_id = match platform {
        RuntimePlatform::Macos => "macos",
        RuntimePlatform::Linux => "ubuntu",
        RuntimePlatform::Windows => "windows",
    };
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("shell/demo/shine.toml", b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\nplatforms = ['unix']\n[files.permissions]\nschema_version = 1\n".to_vec())
            .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
            .file(format!("sys/{os_id}/shine.toml"), b"version = 2\n[[items]]\nid = 'managed'\nlabel = 'Managed'\nmode = 'managed'\ndriver = 'split-dns'\nrequires_admin = true\nrequired_env = ['DOMAIN', 'SERVERS']\npermissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}\n[items.config]\ndomain_env = 'DOMAIN'\nservers_env = 'SERVERS'\n".to_vec())
            .file(format!("sys/{os_id}/managed.txt"), b"managed".to_vec())
            .build();
    let (mut runtime, host) = observation_runtime(snapshot);
    runtime.context_mut_for_test().env.extend([
        ("DOMAIN".into(), "corp.test".into()),
        ("SERVERS".into(), "10.0.0.53".into()),
    ]);
    if platform.is_unix() {
        let shell = runtime.plan_shells(shell_install_request()).await.unwrap();
        assert!(shell.is_ready());
    }
    let sys = runtime
        .plan_managed_sys(SysManagedPlanRequest {
            skip_admin: false,
            operation: LifecycleOperation::Install,
            os_id: os_id.to_string(),
            target: Some("managed".to_string()),
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(sys.is_ready());
    assert!(!host.operations().iter().any(|operation| matches!(
        operation,
        crate::runtime::HostOperation::Write(_)
            | crate::runtime::HostOperation::Remove(_)
            | crate::runtime::HostOperation::Run { .. }
            | crate::runtime::HostOperation::ApplySplitDns { .. }
            | crate::runtime::HostOperation::RemoveSplitDns { .. }
    )));
}

#[tokio::test]
async fn missing_shell_template_inputs_block_approval_without_mutation() {
    let mut missing = runtime(transformed_shell_snapshot(b"@@PRIVATE_INPUT@@"));
    missing.context_mut_for_test().platform = RuntimePlatform::Linux;
    missing.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    let plan = missing.plan_shells(shell_install_request()).await.unwrap();
    assert!(!plan.is_ready());
    assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step.diagnostic_codes == ["shell_template_inputs_missing"]
    }));
    let json = serde_json::to_string(&plan).unwrap();
    assert!(!json.contains("PRIVATE_INPUT"));
    assert!(!json.contains("undefined template"));
    assert!(
        missing
            .host()
            .operations()
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );

    // Other rendering errors must not be mistaken for absent input.
    let mut invalid = runtime(transformed_shell_snapshot(&[0xff]));
    invalid.context_mut_for_test().platform = RuntimePlatform::Linux;
    invalid.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    assert!(invalid.plan_shells(shell_install_request()).await.is_err());
}

#[tokio::test]
async fn shell_plan_and_cache_exclude_inactive_platform_sources() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\nplatforms = ['unix']\n[files.permissions]\nschema_version = 1\n\n[[files]]\nsource = 'demo.ps1'\ntarget = 'demo'\nplatforms = ['windows']\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/demo/demo.sh", b"#!/bin/sh\necho demo\n".to_vec())
            .file("shell/demo/demo.ps1", b"Write-Output demo\n".to_vec())
            .file("shell/demo/helper.txt", b"shared helper\n".to_vec())
            .file(
                "shell/syntax/shine.toml",
                b"[[files]]\nsource = 'native.sh'\ntarget = 'native'\n[files.permissions]\nschema_version = 1\n\n[[files]]\nsource = 'native.ps1'\ntarget = 'native'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/syntax/native.sh", b"#!/bin/sh\necho native\n".to_vec())
            .file(
                "shell/syntax/native.ps1",
                b"Write-Output native\n".to_vec(),
            )
            .build();
    let mut runtime = runtime(snapshot);
    runtime.context_mut_for_test().platform = RuntimePlatform::Linux;
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    let request = shell_install_request();

    let plan = runtime.plan_shells(request.clone()).await.unwrap();

    assert!(plan.is_ready());
    let inactive_cache = review_path(
        runtime.context(),
        &runtime.context().presets_dir.join("shell/demo/demo.ps1"),
    );
    assert!(!plan.permissions.required.iter().any(|permission| matches!(
        permission,
        PermissionV1::Filesystem { path, .. } if path == &inactive_cache
    )));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .install_shells_approved(request, &approval)
        .await
        .unwrap();
    let cache = runtime.context().presets_dir.join("shell/demo");
    assert!(runtime.host().read(&cache.join("demo.sh")).await.is_ok());
    assert!(runtime.host().read(&cache.join("helper.txt")).await.is_ok());
    assert!(runtime.host().read(&cache.join("demo.ps1")).await.is_err());

    runtime.context_mut_for_test().platform = RuntimePlatform::Windows;
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Bash;
    let categories = runtime.shell_categories(Some("demo")).unwrap();
    assert_eq!(categories.len(), 1);
    assert!(categories[0].files.is_empty());
    let effective = runtime
        .effective_shell_cache_logicals(&categories[0])
        .unwrap();
    assert!(!effective.contains("shell/demo/demo.ps1"));

    let syntax = runtime.shell_categories(Some("syntax")).unwrap();
    assert_eq!(syntax[0].files.len(), 1);
    assert_eq!(syntax[0].files[0].source_rel, PathBuf::from("native.sh"));
    let effective = runtime.effective_shell_cache_logicals(&syntax[0]).unwrap();
    assert!(effective.contains("shell/syntax/native.sh"));
    assert!(!effective.contains("shell/syntax/native.ps1"));
}

#[tokio::test]
async fn shell_upgrade_plans_only_profile_files_that_need_reconciliation() {
    let metadata = b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n";
    let snapshot = |script: &[u8]| {
        PresetSnapshot::builder(PresetSourceKind::External)
            .file("shell/demo/shine.toml", metadata.to_vec())
            .file("shell/demo/demo.sh", script.to_vec())
            .build()
    };
    let installed = external_shell_runtime(snapshot(b"echo old\n"));
    installed.host().put_file(
        installed
            .context()
            .presets_dir
            .join("shell/demo/shine.toml"),
        metadata.to_vec(),
    );
    installed.host().put_file(
        installed.context().presets_dir.join("shell/demo/demo.sh"),
        b"echo old\n".to_vec(),
    );
    let install = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&installed.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    installed
        .install_shells_approved(install, &approval)
        .await
        .unwrap();

    let mut changed = CoreRuntime::new(
        installed.host().clone(),
        installed.context().clone(),
        snapshot(b"echo new\n"),
    );
    trust_current_external_shell(&mut changed);
    changed.host().put_file(
        changed.context().presets_dir.join("shell/demo/demo.sh"),
        b"echo new\n".to_vec(),
    );
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Upgrade,
        ..shell_install_request()
    };
    let plan = changed.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.resource.as_deref() == Some("shared-snapshot") && step.action == PlanActionV1::Update
    }));
    assert!(!plan.steps.iter().any(|step| step.target == "shell/profile"));
    let shell_config = changed.context().shell_config_paths[0].clone();
    let config_label = review_path(changed.context(), &shell_config);
    assert!(!plan.permissions.required.iter().any(|permission| {
        matches!(permission, PermissionV1::Filesystem { path, .. } if path == &config_label)
    }));
    let config_before = changed.host().read(&shell_config).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    changed
        .upgrade_shells_approved(request.clone(), &approval)
        .await
        .unwrap();
    assert_eq!(
        changed.host().read(&shell_config).await.unwrap(),
        config_before
    );

    let managed_profile = crate::runtime::managed_shell_profile_path(
        &changed.context().shine_dir,
        changed.context().shell,
    );
    changed
        .host()
        .put_file(&managed_profile, b"old profile\n".to_vec());
    let profile_label = review_path(changed.context(), &managed_profile);
    let profile_drift = changed.plan_shells(request.clone()).await.unwrap();
    assert!(profile_drift.steps.iter().any(|step| {
        step.target == "shell/profile" && step.resource.as_deref() == Some(profile_label.as_str())
    }));
    assert!(
        !profile_drift.permissions.required.iter().any(|permission| {
            matches!(permission, PermissionV1::Filesystem { path, .. } if path == &config_label)
        })
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&profile_drift).unwrap();
    changed
        .upgrade_shells_approved(request.clone(), &approval)
        .await
        .unwrap();

    changed
        .host()
        .put_file(&shell_config, b"user config\n".to_vec());
    let drifted = changed.plan_shells(request.clone()).await.unwrap();
    assert!(drifted.is_ready());
    assert!(drifted.steps.iter().any(|step| {
        step.target == "shell/profile"
            && step.resource.as_deref() == Some(config_label.as_str())
            && step.action == PlanActionV1::Update
    }));
    assert!(
        drifted
            .permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: config_label,
            })
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&drifted).unwrap();
    changed
        .upgrade_shells_approved(request.clone(), &approval)
        .await
        .unwrap();
    let updated = String::from_utf8(changed.host().read(&shell_config).await.unwrap()).unwrap();
    assert!(updated.contains(crate::runtime::profile::SHELL_SENTINEL_START));

    let source_metadata = b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\nneeds_source = true\n";
    let source_snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .file("shell/demo/shine.toml", source_metadata.to_vec())
        .file("shell/demo/demo.sh", b"echo new\n".to_vec())
        .build();
    let mut source_changed = CoreRuntime::new(
        changed.host().clone(),
        changed.context().clone(),
        source_snapshot,
    );
    trust_current_external_shell(&mut source_changed);
    source_changed.host().put_file(
        source_changed
            .context()
            .presets_dir
            .join("shell/demo/shine.toml"),
        source_metadata.to_vec(),
    );
    let plan = source_changed.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.target == "shell/profile" && step.resource.as_deref() == Some(profile_label.as_str())
    }));
    assert!(!plan.permissions.required.iter().any(|permission| {
            matches!(permission, PermissionV1::Filesystem { path, .. } if path == &review_path(source_changed.context(), &shell_config))
        }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    source_changed
        .upgrade_shells_approved(request, &approval)
        .await
        .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn external_shell_requires_current_target_local_trust() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n[files.permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n"
                    .to_vec(),
            )
            .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let mut runtime = external_shell_runtime(snapshot);
    runtime.context_mut_for_test().trust_grants.clear();
    let request = shell_install_request();

    let blocked = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(!blocked.is_ready());
    assert!(blocked.steps.iter().any(|step| {
        step.target == "shell/demo/demo"
            && step
                .diagnostic_codes
                .contains(&"shell_external_code_not_allowed".to_string())
    }));

    trust_current_external_shell(&mut runtime);
    assert!(runtime.plan_shells(request).await.unwrap().is_ready());
}

#[cfg(unix)]
#[tokio::test]
async fn live_external_shell_requires_development_trust() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .base_root("/external")
        .file(
            "shell/demo/shine.toml",
            b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n".to_vec(),
        )
        .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
        .build();
    let mut runtime = external_shell_runtime(snapshot);
    runtime.context_mut_for_test().external_shell_mode = ExternalShellMode::Live;
    let request = shell_install_request();

    let blocked = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(!blocked.is_ready());
    assert!(blocked.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"shell_live_requires_development_trust".to_string())
    }));

    let requirements = runtime
        .external_code_requirements("shell/demo/demo")
        .await
        .unwrap()
        .requirements;
    runtime.context_mut_for_test().trust_grants = requirements
        .iter()
        .map(|requirement| {
            crate::trust::TrustGrantV1::for_development_requirement(requirement).unwrap()
        })
        .collect();
    assert!(runtime.plan_shells(request).await.unwrap().is_ready());
}

#[tokio::test]
async fn occupied_embedded_shell_cache_rollback_blocks_before_mutation() {
    let runtime = runtime(shell_launcher_snapshot());
    let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&source);
    runtime.host().put_file(&rollback, b"occupied".to_vec());
    let plan = runtime.plan_shells(shell_install_request()).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.resource.as_deref() == Some("preset-cache")
            && step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"shell_cache_rollback_occupied".to_string())
    }));
    assert!(runtime.host().metadata(&source).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"occupied");
}

#[tokio::test]
async fn shell_upgrade_after_source_relocation_retains_receipt_owned_bun_launchers() {
    let (runtime, request) = relocated_bun_shell_runtime().await;
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"shell_snapshot_replace_transaction".into())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .upgrade_shells_approved(request, &approval)
        .await
        .unwrap();
    let manifest = ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    for name in ["compress", "convert", "resize"] {
        let target = format!("shell/demo/img-{name}");
        let receipt = manifest.find(&target).unwrap();
        let expected = runtime
            .context()
            .shine_dir
            .join(format!("installed/shell/demo/{name}.ts"));
        assert_eq!(receipt.source_path, expected);
        let spec = shell_link_spec_from_manifest_entry(receipt).unwrap();
        for resource in prepare_launcher_resources(&runtime.context().bin_dir, &spec) {
            assert!(
                prepared_launcher_resource_is_exact(runtime.host(), &resource)
                    .await
                    .unwrap()
            );
        }
        assert_eq!(
            runtime.host().read(&expected).await.unwrap(),
            b"console.log('fixture');\n"
        );
    }
    let snapshot = runtime.context().shine_dir.join("installed/shell/demo");
    for path in [
        shell_snapshot_stage_path(&snapshot),
        shell_snapshot_rollback_path(&snapshot),
        runtime
            .context()
            .shine_dir
            .join("shell-operation-journal.toml"),
    ] {
        assert!(runtime.host().metadata(&path).await.is_err());
    }
}

#[tokio::test]
async fn shell_upgrade_after_source_relocation_still_blocks_foreign_launchers() {
    let (runtime, request) = relocated_bun_shell_runtime().await;
    let launcher = command_path_for_name(&runtime.context().bin_dir, "img-compress".as_ref());
    let foreign = b"#!/bin/sh\necho foreign\n";
    runtime.host().put_file(&launcher, foreign.to_vec());
    let plan = runtime.plan_shells(request).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(
        |step| step.target == "shell/demo/img-compress" && step.action == PlanActionV1::Blocked
    ));
    assert_eq!(runtime.host().read(&launcher).await.unwrap(), foreign);
}

#[tokio::test]
async fn occupied_shell_launcher_rollback_blocks_before_update() {
    let original = installed_shell_runtime().await;
    let runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        shell_bun_launcher_snapshot(),
    );
    assert_occupied_launcher_blocks(&runtime, shell_install_request()).await;
}

#[tokio::test]
async fn occupied_shell_launcher_rollback_blocks_before_removal() {
    let runtime = installed_shell_runtime().await;
    assert_occupied_launcher_blocks(&runtime, shell_uninstall_request()).await;
}

async fn assert_occupied_launcher_blocks(
    runtime: &CoreRuntime<InMemoryHost>,
    request: ShellPlanRequest,
) {
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let rollback = managed_file_rollback_path(&launcher);
    runtime.host().put_file(&rollback, b"user-owned".to_vec());

    let plan = runtime.plan_shells(request).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"shell_launcher_rollback_occupied".to_string())
    }));
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"user-owned");
}

#[cfg(not(unix))]
#[tokio::test]
async fn shell_plan_binds_both_windows_launcher_resources() {
    let runtime = runtime(shell_launcher_snapshot());
    let plan = runtime.plan_shells(shell_install_request()).await.unwrap();
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let cmd = launcher.with_extension("cmd");
    for destination in [launcher, cmd] {
        assert!(
            plan.permissions
                .required
                .contains(&PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: review_path(runtime.context(), &destination),
                })
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn shell_overlay_launcher_ownership_matches_inspection_and_plan() {
    for retain_overlay in [true, false] {
        let original = installed_shell_runtime().await;
        let mut context = original.context().clone();
        let overlay = context.home_dir.join("overlay");
        context.overlay_dir = retain_overlay.then_some(overlay.clone());
        let source = overlay.join("shell/demo/demo.sh");
        let (mut manifest, _) = load_shell_manifest(original.host(), &context.shine_dir)
            .await
            .unwrap();
        // Only the recorded overlay source exists. A leftover unreceipted
        // Embedded script would be an independent cache conflict.
        original
            .host()
            .remove_file(&manifest.entries[0].source_path)
            .await
            .unwrap();
        manifest.entries[0].source_path = source.clone();
        original.host().put_file(
            context.shine_dir.join("shell-manifest.toml"),
            toml::to_string(&manifest).unwrap().into_bytes(),
        );
        let launcher = command_path_for_name(&context.bin_dir, "demo".as_ref());
        original.host().remove_file(&launcher).await.unwrap();
        original.host().put_file(
            &launcher,
            format!(
                "#!/bin/sh\n# shine-managed\n# shine-target: {}\n",
                source.display()
            )
            .into_bytes(),
        );
        let runtime = CoreRuntime::new(original.host().clone(), context, shell_launcher_snapshot());
        assert!(!runtime.inspect_shells().await.unwrap()[0].link_conflict);
        let plan = runtime
            .plan_shells(ShellPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: None,
                ..shell_install_request()
            })
            .await
            .unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        assert!(!plan.steps.iter().any(|step| {
            step.diagnostic_codes
                .contains(&"shell_foreign_launcher_conflict".to_string())
        }));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn shell_legacy_symlink_repair_stays_inside_managed_roots() {
    for managed in [true, false] {
        let runtime = installed_shell_runtime().await;
        let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
        let target = if managed {
            runtime.context().shine_dir.join("legacy.sh")
        } else {
            runtime.context().home_dir.join("user.sh")
        };
        runtime.host().put_file(&target, b"#!/bin/sh\n".to_vec());
        runtime.host().remove_file(&launcher).await.unwrap();
        runtime.host().symlink(&target, &launcher).await.unwrap();
        assert_eq!(
            runtime.inspect_shells().await.unwrap()[0].link_conflict,
            !managed
        );
        let plan = runtime
            .plan_shells(ShellPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: Some("demo".to_string()),
                ..shell_install_request()
            })
            .await
            .unwrap();
        assert_eq!(plan.is_ready(), managed, "{plan:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn shell_missing_preset_blocks_shared_snapshot_replacement() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .file("shell/demo/shine.toml", b"[[files]]\nsource = 'one.sh'\n[files.permissions]\nschema_version = 1\n[[files]]\nsource = 'two.sh'\n[files.permissions]\nschema_version = 1\n".to_vec())
            .file("shell/demo/one.sh", b"#!/bin/sh\necho one\n".to_vec())
            .file("shell/demo/two.sh", b"#!/bin/sh\necho two\n".to_vec()).build();
    let original = external_shell_runtime(snapshot);
    for (logical, bytes) in original.presets().files() {
        original
            .host()
            .put_file(original.context().presets_dir.join(logical), bytes.clone());
    }
    let install = ShellPlanRequest {
        target: Some("demo".to_string()),
        ..shell_install_request()
    };
    let plan = original.plan_shells(install.clone()).await.unwrap();
    original
        .install_shells_approved(install, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .file(
            "shell/demo/shine.toml",
            b"[[files]]\nsource = 'two.sh'\n[files.permissions]\nschema_version = 1\n".to_vec(),
        )
        .file("shell/demo/two.sh", b"#!/bin/sh\necho changed\n".to_vec())
        .build();
    let mut runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        snapshot,
    );
    trust_current_external_shell(&mut runtime);
    for (logical, bytes) in runtime.presets().files() {
        runtime
            .host()
            .put_file(runtime.context().presets_dir.join(logical), bytes.clone());
    }
    runtime
        .host()
        .remove_file(&runtime.context().presets_dir.join("shell/demo/one.sh"))
        .await
        .unwrap();
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Upgrade,
        target: Some("demo".to_string()),
        ..shell_install_request()
    };
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"shell_snapshot_contains_missing_preset".to_string())
    }));
    let uninstall = ShellPlanRequest {
        operation: LifecycleOperation::Uninstall,
        target: Some("demo/one".to_string()),
        ..shell_install_request()
    };
    let plan = runtime.plan_shells(uninstall.clone()).await.unwrap();
    assert!(plan.is_ready(), "{plan:?}");
    runtime
        .uninstall_shells_approved(
            uninstall,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(plan.is_ready(), "{plan:?}");
    runtime
        .upgrade_shells_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn shell_missing_preset_foreign_launcher_remains_blocked() {
    let original = installed_shell_runtime().await;
    let runtime = CoreRuntime::new(
        original.host().clone(),
        original.context().clone(),
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    );
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    runtime.host().remove_file(&launcher).await.unwrap();
    runtime.host().put_file(&launcher, b"user owned".to_vec());
    let rows = runtime.inspect_shells().await.unwrap();
    assert!(rows[0].preset_missing && rows[0].link_conflict);
    let plan = runtime
        .plan_shells(ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: None,
            ..shell_install_request()
        })
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert_eq!(runtime.host().read(&launcher).await.unwrap(), b"user owned");
}

#[tokio::test]
async fn foreign_shell_launcher_blocks_without_mutation() {
    if !RuntimePlatform::current().is_unix() {
        return;
    }
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("shell/demo/shine.toml", b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n[files.permissions]\nschema_version = 1\n".to_vec())
            .file("shell/demo/demo.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let runtime = runtime(snapshot);
    let launcher = command_path_for_name(&runtime.context().bin_dir, "demo".as_ref());
    let request = shell_install_request();
    let missing = runtime.plan_shells(request.clone()).await.unwrap();
    runtime
        .host()
        .put_file(&launcher, b"#!/bin/sh\necho user\n".to_vec());
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"shell_foreign_launcher_conflict".to_string())
    }));
    assert_ne!(missing.inputs.state, plan.inputs.state);
    let forced = runtime
        .plan_shells(ShellPlanRequest {
            force: true,
            ..request
        })
        .await
        .unwrap();
    assert!(forced.is_ready());
    assert!(forced.steps.iter().any(|step| {
        step.action == PlanActionV1::Update
            && step
                .diagnostic_codes
                .contains(&"shell_foreign_launcher_override".to_string())
    }));
    assert_ne!(plan.fingerprint().unwrap(), forced.fingerprint().unwrap());
}

#[tokio::test]
async fn shell_install_rejects_ambiguous_loader_before_touching_personal_commands() {
    let runtime = runtime(shell_launcher_snapshot());
    let path = &runtime.context().shell_config_paths[0];
    let original = b"# >>> shine >>>\nmy_command\n# >>> shine >>>\nold_loader\n# <<< shine <<<\n";
    runtime.host().put_file(path, original.to_vec());
    let error = runtime
        .plan_shells(shell_install_request())
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("ambiguous Shine Shell loader"),
        "{error:#}"
    );
    assert_eq!(runtime.host().read(path).await.unwrap(), original);
}

#[tokio::test]
async fn completion_refuses_app_owned_startup_before_writing_either_profile() {
    let runtime = runtime(shell_launcher_snapshot());
    let path = &runtime.context().shell_config_paths[0];
    seed_static_copy_app(&runtime, b"app", None).await;
    let mut app = app_manifest(&runtime).await;
    app.entries[0].destination = path.clone();
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    runtime.host().put_file(path, b"owned by App\n".to_vec());
    let since = runtime.host().operations().len();
    let error = runtime.install_shell_completion(false).await.unwrap_err();
    assert!(error.to_string().contains("App"), "{error:#}");
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ))
    );
}

#[tokio::test]
async fn completion_checks_all_startup_markers_before_refreshing_managed_profile() {
    let mut runtime = runtime(shell_launcher_snapshot());
    let bad = runtime.context().home_dir.join("second.rc");
    runtime
        .context_mut_for_test()
        .shell_config_paths
        .push(bad.clone());
    runtime
        .host()
        .put_file(&bad, b"# >>> shine >>>\npersonal\n".to_vec());
    let since = runtime.host().operations().len();
    assert!(runtime.install_shell_completion(false).await.is_err());
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ))
    );
}

#[tokio::test]
async fn completion_recognizes_only_the_exact_previous_bash_profile() {
    use crate::runtime::profile::{is_legacy_inline_loader, managed_profile_snippet};

    let runtime = runtime(shell_launcher_snapshot());
    let ctx = runtime.context();
    let current = managed_profile_snippet(ctx.shell, &ctx.bin_dir, &ctx.home_dir, &[]);
    let (prefix, _) = current.split_once("if command -v shine").unwrap();
    let old = format!(
        "{prefix}if command -v shine >/dev/null 2>&1; then\n  source <(COMPLETE=bash shine)\nfi\n"
    );
    let profiles = runtime.managed_shell_profiles().await.unwrap();
    let profile = profiles
        .iter()
        .find(|p| p.path.ends_with("profile.sh"))
        .unwrap();
    assert!(profile.matches(current.as_bytes()));
    for (body, owned) in [(&old, true), (&format!("{old}# personal edit\n"), false)] {
        assert_eq!(profile.matches(body.as_bytes()), owned);
        let block = format!("# >>> shine >>>\n{body}# <<< shine <<<").replace('\n', "\r\n");
        assert_eq!(
            is_legacy_inline_loader(&block, ctx.shell, &ctx.bin_dir, &ctx.home_dir, &[]),
            owned
        );
    }
}

#[tokio::test]
async fn completion_and_profile_reconciliation_keep_an_equivalent_crlf_loader_in_place() {
    let runtime = runtime(shell_launcher_snapshot());
    runtime.install_shell_completion(false).await.unwrap();
    let path = &runtime.context().shell_config_paths[0];
    let loader = String::from_utf8(runtime.host().read(path).await.unwrap()).unwrap();
    let personal = format!("before\r\n{}after\r\n", loader.replace('\n', "\r\n"));
    runtime.host().put_file(path, personal.as_bytes().to_vec());
    let report = runtime.install_shell_completion(false).await.unwrap();
    assert_eq!(
        report.profile.config_status,
        crate::runtime::PathUpdateStatus::AlreadyConfigured
    );
    let changes = crate::runtime::shell::prepare_shell_profile_files(
        runtime.host(),
        runtime.context(),
        &Default::default(),
        crate::runtime::shell::ShellProfileEdit::Refresh,
    )
    .await
    .unwrap();
    assert!(changes.is_empty());
    assert_eq!(
        runtime.host().read(path).await.unwrap(),
        personal.as_bytes()
    );
}

#[tokio::test]
async fn shell_uninstall_preserves_app_owned_profile_and_rollback_paths() {
    let runtime = runtime(shell_launcher_snapshot());
    runtime.install_shell_completion(false).await.unwrap();
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    let startup = runtime.context().shell_config_paths[0].clone();
    let mut request = shell_uninstall_request();
    request.target = None;
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    seed_static_copy_app(&runtime, b"app", None).await;
    let mut app = app_manifest(&runtime).await;
    for claimed in [
        &profile,
        &startup,
        &crate::action::managed_file_rollback_path(&profile),
    ] {
        app.entries[0].destination = claimed.clone();
        app.save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let since = runtime.host().operations().len();
        let blocked = runtime.plan_shells(request.clone()).await.unwrap();
        assert_plan_diagnostic(&blocked, "app_shell_profile_ownership_conflict");
        assert!(
            runtime
                .uninstall_shells_approved(request.clone(), &approval)
                .await
                .is_err()
        );
        assert!(
            runtime
                .preview_uninstall_shells(crate::runtime::ShellUninstallRequest {
                    target: None,
                    purge: true,
                    dry_run: true
                })
                .await
                .is_err()
        );
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|op| matches!(
                    op,
                    HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
                ))
        );
    }
}

mod self_uninstall {
    use super::*;
    use crate::runtime::ShellType;

    fn script_paths(runtime: &CoreRuntime<InMemoryHost>) -> [PathBuf; 3] {
        let root = runtime.context().shine_dir.join("shell");
        ["config.fish", "profile.ps1", "profile.sh"].map(|name| root.join(name))
    }

    struct CheckLocks {
        occupy_rollback: Option<PathBuf>,
    }
    impl crate::runtime::SelfUninstallCheck<InMemoryHost> for CheckLocks {
        fn check<'a>(
            &'a self,
            runtime: &'a CoreRuntime<InMemoryHost>,
        ) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
            Box::pin(async move {
                let locks: Vec<_> = runtime
                    .host()
                    .operations()
                    .into_iter()
                    .filter(|op| {
                        matches!(
                            op,
                            HostOperation::AcquireOperationLock(_)
                                | HostOperation::AcquirePrivilegedOperation
                        )
                    })
                    .collect();
                let root = &runtime.context().shine_dir;
                assert!(locks.ends_with(&[
                    HostOperation::AcquireOperationLock(root.join("app-lifecycle.lock")),
                    HostOperation::AcquireOperationLock(root.join("shell-lifecycle.lock")),
                    HostOperation::AcquireOperationLock(root.join("self-install.lock")),
                    HostOperation::AcquirePrivilegedOperation,
                ]));
                if let Some(path) = &self.occupy_rollback {
                    runtime.host().put_file(path, b"late arrival".to_vec());
                }
                Ok(())
            })
        }
    }

    async fn installed_profiles() -> (CoreRuntime<InMemoryHost>, ShellPlanRequest, PlanApprovalV1) {
        let mut runtime = runtime(shell_launcher_snapshot());
        runtime.context_mut_for_test().shell_config_paths.clear();
        for shell in [ShellType::Fish, ShellType::PowerShell, ShellType::Zsh] {
            runtime.context_mut_for_test().shell = shell;
            runtime.install_shell_completion(false).await.unwrap();
        }
        runtime.context_mut_for_test().self_uninstall_shell_profiles = true;
        let mut remove = shell_uninstall_request();
        remove.target = None;
        let plan = runtime.plan_shells(remove.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        (runtime, remove, approval)
    }

    #[tokio::test]
    async fn preview_is_read_only_and_apply_requires_inventory() {
        let (runtime, remove, approval) = installed_profiles().await;
        let start = runtime.host().operations().len();
        let preview = runtime
            .preview_uninstall_shells(ShellUninstallRequest {
                target: None,
                dry_run: true,
                purge: remove.purge,
            })
            .await
            .unwrap();
        assert_eq!(
            preview.profile.unwrap().managed_profiles,
            script_paths(&runtime)
        );
        assert!(
            runtime.host().operations()[start..]
                .iter()
                .all(|op| matches!(op, HostOperation::Read(_)))
        );
        assert!(
            runtime
                .uninstall_shells_approved(remove, &approval)
                .await
                .is_err(),
            "self uninstall requires the frontend's installation check"
        );
    }

    #[tokio::test]
    async fn rollback_conflicts_block_before_and_after_inventory_check() {
        let (runtime, remove, approval) = installed_profiles().await;
        let host = runtime.host();
        let fish = runtime.context().shine_dir.join("shell/config.fish");
        let original = host.read(&fish).await.unwrap();
        let rollback = managed_file_rollback_path(&fish);
        host.put_file(&rollback, b"occupied".to_vec());
        assert_plan_diagnostic(
            &runtime.plan_shells(remove.clone()).await.unwrap(),
            "shell_profile_rollback_occupied",
        );
        host.remove_file(&rollback).await.unwrap();

        let runtime = runtime.with_self_uninstall_check(Box::new(CheckLocks {
            occupy_rollback: Some(rollback.clone()),
        }));
        let error = runtime
            .uninstall_shells_approved(remove, &approval)
            .await
            .err()
            .expect("late rollback conflicts must block removal");
        assert!(
            error.to_string().contains("rollback path is occupied"),
            "{error:#}"
        );
        let host = runtime.host();
        assert_eq!(host.read(&rollback).await.unwrap(), b"late arrival");
        assert_eq!(host.read(&fish).await.unwrap(), original);
        assert_eq!(runtime.shell_operation_journal_bytes().await.unwrap(), None);
    }

    #[tokio::test]
    async fn changed_line_endings_require_fresh_approval_for_all_scripts() {
        let (runtime, remove, approval) = installed_profiles().await;
        let runtime = runtime.with_self_uninstall_check(Box::new(CheckLocks {
            occupy_rollback: None,
        }));
        let host = runtime.host();
        let paths = script_paths(&runtime);
        // EOL-equivalent bytes still belong to Shine but invalidate exact approval.
        let fish = &paths[0];
        let original = String::from_utf8(host.read(fish).await.unwrap()).unwrap();
        host.put_file(fish, original.replace('\n', "\r\n").into_bytes());
        let mut before = BTreeMap::new();
        for path in &paths {
            before.insert(path, host.read(path).await.unwrap());
        }
        let error = runtime
            .uninstall_shells_approved(remove.clone(), &approval)
            .await
            .err()
            .expect("stale self-uninstall approval");
        assert_eq!(
            error.downcast_ref::<crate::plan::PlanApprovalError>(),
            Some(&crate::plan::PlanApprovalError::PlanChanged)
        );
        for (path, bytes) in before {
            assert_eq!(host.read(path).await.unwrap(), bytes);
        }
        assert_eq!(runtime.shell_operation_journal_bytes().await.unwrap(), None);

        let fresh = runtime.plan_shells(remove.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&fresh).unwrap();
        let report = runtime
            .uninstall_shells_approved(remove, &approval)
            .await
            .unwrap();
        assert_eq!(report.profile.unwrap().managed_profiles, paths);
        for path in paths {
            assert!(host.metadata(&path).await.is_err_and(|e| e.is_not_found()));
        }
    }
}

#[tokio::test]
async fn targeted_shell_uninstall_reviews_only_profile_changes_for_remaining_commands() {
    let runtime = runtime(shell_launcher_snapshot());
    let install = shell_install_request();
    let plan = runtime.plan_shells(install.clone()).await.unwrap();
    runtime
        .install_shells_approved(install, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    let startup = &runtime.context().shell_config_paths[0];
    let original = runtime.host().read(startup).await.unwrap();
    runtime
        .host()
        .put_file(&profile, b"old generated profile".to_vec());
    // The last targeted removal refreshes the generated file, leaving the startup loader alone.
    seed_static_copy_app(&runtime, b"app", None).await;
    let mut app = app_manifest(&runtime).await;
    app.entries[0].destination = startup.clone();
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let remove = shell_uninstall_request();
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let preview = runtime
        .preview_uninstall_shells(crate::runtime::ShellUninstallRequest {
            target: remove.target.clone(),
            purge: remove.purge,
            dry_run: true,
        })
        .await
        .unwrap();
    let expected = preview.profile.unwrap();
    assert_eq!(expected.refreshed_paths, vec![profile.clone()]);
    assert!(expected.config_paths.is_empty() && expected.managed_profiles.is_empty());
    app.entries[0].destination = profile;
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_plan_diagnostic(
        &runtime.plan_shells(remove.clone()).await.unwrap(),
        "app_shell_profile_ownership_conflict",
    );
    assert!(
        runtime
            .uninstall_shells_approved(remove.clone(), &approval)
            .await
            .is_err()
    );
    app.entries[0].destination = startup.clone();
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let applied = runtime
        .uninstall_shells_approved(remove, &approval)
        .await
        .unwrap();
    assert_eq!(applied.profile.unwrap(), expected);
    assert_eq!(runtime.host().read(startup).await.unwrap(), original);
}

#[tokio::test]
async fn shell_deployment_rechecks_app_profile_claims_before_any_writes() {
    for operation in [LifecycleOperation::Install, LifecycleOperation::Upgrade] {
        let runtime = runtime(shell_launcher_snapshot());
        let mut request = shell_install_request();
        if operation == LifecycleOperation::Upgrade {
            let plan = runtime.plan_shells(request.clone()).await.unwrap();
            runtime
                .install_shells_approved(
                    request.clone(),
                    &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
                )
                .await
                .unwrap();
            request.target = Some("demo".into());
        }
        request.operation = operation;
        let startup = &runtime.context().shell_config_paths[0];
        runtime
            .host()
            .put_file(startup, b"personal config\n".to_vec());
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        seed_static_copy_app(&runtime, b"app", None).await;
        let mut app = app_manifest(&runtime).await;
        app.entries[0].destination = startup.clone();
        app.save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let since = runtime.host().operations().len();
        let blocked = runtime.plan_shells(request.clone()).await.unwrap();
        assert_plan_diagnostic(&blocked, "app_shell_profile_ownership_conflict");
        if operation == LifecycleOperation::Install {
            assert!(
                runtime
                    .install_shells_approved(request, &approval)
                    .await
                    .is_err()
            );
        } else {
            assert!(
                runtime
                    .upgrade_shells_approved(request, &approval)
                    .await
                    .is_err()
            );
        }
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|op| matches!(
                    op,
                    HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
                ))
        );
    }
}

#[tokio::test]
async fn targeted_shell_uninstall_binds_profile_rendered_from_other_receipts() {
    let runtime = installed_shell_runtime().await;
    let mut manifest = ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let mut sibling = manifest.entries[0].clone();
    sibling.category = "other".into();
    sibling.command = "remaining".into();
    sibling.needs_source = false;
    manifest.entries.push(sibling);
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    runtime.host().put_file(&profile, b"old profile".to_vec());
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    manifest.entries.last_mut().unwrap().needs_source = true;
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let fresh = runtime.plan_shells(request.clone()).await.unwrap();
    assert!(fresh.is_ready());
    assert_ne!(plan.fingerprint().unwrap(), fresh.fingerprint().unwrap());
    assert!(
        runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .is_err()
    );
    assert_eq!(runtime.host().read(&profile).await.unwrap(), b"old profile");
}

#[tokio::test]
async fn shell_profile_rollback_occupancy_blocks_only_a_planned_change() {
    let runtime = installed_shell_runtime().await;
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    let rollback = crate::action::managed_file_rollback_path(&profile);
    runtime.host().put_file(&rollback, b"personal".to_vec());
    let install = runtime.plan_shells(shell_install_request()).await.unwrap();
    assert!(install.is_ready(), "{install:?}");
    let mut remove = shell_uninstall_request();
    remove.target = None;
    let blocked = runtime.plan_shells(remove).await.unwrap();
    assert_plan_diagnostic(&blocked, "shell_profile_rollback_occupied");
    let error = runtime
        .preview_uninstall_shells(crate::runtime::ShellUninstallRequest {
            target: None,
            purge: true,
            dry_run: true,
        })
        .await
        .err()
        .expect("blocked preview");
    assert!(format!("{error:#}").contains("rollback"));
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"personal");
}

#[tokio::test]
async fn shell_uninstall_reviews_only_the_profile_it_will_change() {
    let runtime = runtime(shell_launcher_snapshot());
    runtime.install_shell_completion(false).await.unwrap();
    let startup = &runtime.context().shell_config_paths[0];
    runtime.host().put_file(startup, b"# personal\n".to_vec());
    let mut request = shell_uninstall_request();
    request.target = None;
    let plan = runtime.plan_shells(request).await.unwrap();
    assert!(plan.is_ready());
    for file in [
        startup.clone(),
        crate::action::managed_file_rollback_path(startup),
    ] {
        let label = review_path(runtime.context(), &file);
        assert!(
            !plan
                .permissions
                .required
                .iter()
                .any(|p| matches!(p,PermissionV1::Filesystem {path,..} if path == &label))
        );
    }
}

#[tokio::test]
async fn shell_cache_cleanup_preserves_modified_sources_and_extras() {
    for whole in [true, false] {
        let runtime = installed_shell_runtime().await;
        let root = runtime.context().presets_dir.join("shell/demo");
        let script = root.join("demo.sh");
        let extra = root.join("notes");
        runtime.host().put_file(&script, b"edited".to_vec());
        runtime.host().put_file(&extra, b"notes".to_vec());
        let mut remove = shell_uninstall_request();
        remove.purge = true;
        if whole {
            remove.target = None;
        }
        let plan = runtime.plan_shells(remove.clone()).await.unwrap();
        assert!(
            !plan
                .steps
                .iter()
                .any(|s| s.resource.as_deref() == Some("preset-cache")
                    && s.action == PlanActionV1::Remove)
        );
        let report = runtime
            .uninstall_shells_approved(remove, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap();
        assert!(report.cache.removed.is_empty());
        assert_eq!(runtime.host().read(&script).await.unwrap(), b"edited");
        assert_eq!(runtime.host().read(&extra).await.unwrap(), b"notes");
    }
}

#[tokio::test]
async fn targeted_cache_pruning_leaves_unrelated_directories_alone() {
    let runtime = installed_shell_runtime().await;
    let root = runtime.context().presets_dir.join("shell");
    let sibling = root.join("personal/empty");
    runtime.host().create_dir_all(&sibling).await.unwrap();
    let mut remove = shell_uninstall_request();
    remove.purge = true;
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    runtime
        .uninstall_shells_approved(remove, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    assert!(runtime.host().metadata(&sibling).await.is_ok());
    assert!(
        runtime
            .host()
            .metadata(&root.join("demo/demo.sh"))
            .await
            .is_err()
    );
    assert!(
        runtime
            .host()
            .metadata(&root.join("demo/shine.toml"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn completion_and_install_preserve_another_configurations_loader() {
    let runtime = runtime(shell_launcher_snapshot());
    let context = runtime.context();
    let startup = &context.shell_config_paths[0];
    let other = crate::runtime::managed_shell_profile_path(
        &context.home_dir.join("other-shine"),
        context.shell,
    );
    let loader =
        crate::runtime::profile::shell_config_snippet(context.shell, &other, &context.home_dir);
    runtime.host().put_file(startup, loader.as_bytes().to_vec());
    for force in [false, true] {
        assert!(runtime.install_shell_completion(force).await.is_err());
    }
    assert!(runtime.plan_shells(shell_install_request()).await.is_err());
    assert_eq!(
        runtime.host().read(startup).await.unwrap(),
        loader.as_bytes()
    );
    assert!(
        runtime
            .host()
            .metadata(&crate::runtime::managed_shell_profile_path(
                &context.shine_dir,
                context.shell
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn historical_shell_source_never_becomes_a_cache_by_name_or_equal_bytes() {
    for bytes in [b"old checkout".as_slice(), b"#!/bin/sh\necho demo\n"] {
        let runtime = runtime(shell_launcher_snapshot());
        let source = runtime.context().presets_dir.join("shell/demo/demo.sh");
        runtime.host().put_file(&source, bytes.to_vec());
        for force in [false, true] {
            let request = ShellPlanRequest {
                force,
                ..shell_install_request()
            };
            let plan = runtime.plan_shells(request).await.unwrap();
            assert!(
                !plan.is_ready(),
                "unexpected cache adoption for force={force}"
            );
            assert_plan_diagnostic(&plan, "shell_cache_unverified");
        }
        assert_eq!(runtime.host().read(&source).await.unwrap(), bytes);
        assert!(
            runtime
                .host()
                .metadata(&runtime.context().shine_dir.join("shell-manifest.toml"))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn historical_shell_upgrade_preserves_a_changed_cache_and_receipt() {
    let runtime = installed_shell_runtime().await;
    let script = runtime.context().presets_dir.join("shell/demo/demo.sh");
    let receipt = runtime.context().shine_dir.join("shell-manifest.toml");
    let before = runtime.host().read(&receipt).await.unwrap();
    let request = ShellPlanRequest {
        operation: LifecycleOperation::Upgrade,
        ..shell_install_request()
    };
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().put_file(&script, b"user source".to_vec());
    assert!(
        runtime
            .upgrade_shells_approved(request.clone(), &approval)
            .await
            .is_err()
    );
    let plan = runtime.plan_shells(request).await.unwrap();
    assert!(!plan.is_ready());
    assert_plan_diagnostic(&plan, "shell_cache_unverified");
    assert_eq!(runtime.host().read(&script).await.unwrap(), b"user source");
    assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
}

#[tokio::test]
async fn historical_shell_uninstall_leaves_an_unrelated_snapshot_tree() {
    let runtime = installed_shell_runtime().await;
    let unrelated = runtime
        .context()
        .shine_dir
        .join("installed/shell/demo/notes");
    runtime.host().put_file(&unrelated, b"keep".to_vec());
    let request = shell_uninstall_request();
    let plan = runtime.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&unrelated).await.unwrap(), b"keep");
}

#[tokio::test]
async fn historical_shell_checkout_is_not_a_cache_even_with_an_exact_receipt() {
    let outside = installed_shell_runtime().await;
    outside.host().put_file(
        outside.context().home_dir.join(".git/HEAD"),
        b"unrelated".to_vec(),
    );
    assert!(
        outside
            .plan_shells(shell_install_request())
            .await
            .unwrap()
            .is_ready()
    );
    for git in [".git/HEAD", "presets/.git/HEAD", "presets/shell/demo/.git"] {
        let runtime = installed_shell_runtime().await;
        let root = &runtime.context().presets_dir;
        runtime
            .host()
            .put_file(runtime.context().shine_dir.join(git), b"checkout".to_vec());
        let plan = runtime
            .plan_shells(ShellPlanRequest {
                force: true,
                ..shell_install_request()
            })
            .await
            .unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "shell_cache_unverified");
        let request = shell_uninstall_request();
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        runtime
            .uninstall_shells_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap();
        assert!(
            runtime
                .host()
                .metadata(&root.join("shell/demo/demo.sh"))
                .await
                .is_ok()
        );
    }
}
