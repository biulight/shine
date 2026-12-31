//! Sys regressions.
use super::*;

fn managed_request(
    operation: LifecycleOperation,
    os_id: &str,
    target: Option<&str>,
) -> SysManagedPlanRequest {
    SysManagedPlanRequest {
        skip_admin: false,
        operation,
        os_id: os_id.into(),
        target: target.map(str::to_owned),
        input_versions: PlanningInputVersions::default(),
    }
}

fn bootstrap_observation_runtime(
    snapshot: PresetSnapshot,
) -> (CoreRuntime<ObservationOnlyHost>, InMemoryHost) {
    let (mut runtime, host) = observation_runtime(snapshot);
    let context = runtime.context_mut_for_test();
    context.platform = RuntimePlatform::Linux;
    context.shell = crate::runtime::ShellType::Bash;
    (runtime, host)
}

#[tokio::test]
async fn sys_bootstrap_plan_is_observation_only_and_snapshot_bound() {
    let (runtime, host) =
        bootstrap_observation_runtime(bootstrap_snapshot(PresetSourceKind::Embedded, true));
    let missing = runtime
        .plan_sys_bootstrap(bootstrap_request())
        .await
        .unwrap();
    assert_eq!(missing.operation, PlanOperationV1::SysBootstrap);
    assert!(missing.is_ready());
    assert!(
        missing
            .steps
            .iter()
            .any(|step| { step.target == "sys/tool" && step.action == PlanActionV1::Execute })
    );
    assert!(
        missing
            .permissions
            .required
            .contains(&PermissionV1::Command {
                program: "brew".to_string(),
            })
    );
    assert!(
        host.operations()
            .iter()
            .all(|operation| matches!(operation, crate::runtime::HostOperation::Read(_)))
    );

    host.put_file(
        runtime.context().home_dir.join(".tool-present"),
        b"present".to_vec(),
    );
    let present = runtime
        .plan_sys_bootstrap(bootstrap_request())
        .await
        .unwrap();
    assert!(
        present
            .steps
            .iter()
            .any(|step| { step.target == "sys/tool" && step.action == PlanActionV1::Update })
    );
    assert_ne!(missing.inputs.state, present.inputs.state);
}

#[tokio::test]
async fn sys_bootstrap_permission_scopes_preserve_origins_and_approval() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("sys/ubuntu/shine.toml", br#"version = 2
[[items]]
id = 'script'
label = 'Script'
detect = { kind = 'command', command = 'script-tool' }
install = { kind = 'script', path = 'install/tool.sh' }
permissions = { schema_version = 1, filesystem = [{ access = ['execute'], base = 'preset', path = 'install/tool.sh' }], commands = ['curl'], network = [{ scope = 'host', host = 'example.com' }] }
[[items]]
id = 'package'
label = 'Package'
detect = { kind = 'command', command = 'package-tool' }
install = { kind = 'package', provider = 'apt', package = 'package-tool' }
permissions = { schema_version = 1 }
"#.to_vec())
            .file("sys/ubuntu/install/tool.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let (mut runtime, host) = bootstrap_observation_runtime(snapshot);
    runtime
        .context_mut_for_test()
        .proxy_env
        .insert("HTTPS_PROXY".to_string(), "private-proxy-value".to_string());
    let mut request = bootstrap_request();
    request.item_ids = vec!["script".to_string(), "package".to_string()];
    let plan = runtime.plan_sys_bootstrap(request).await.unwrap();
    assert!(plan.is_ready());
    assert_eq!(
        plan.permission_scopes
            .iter()
            .map(|scope| scope.target.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("sys/script"), Some("sys/package"), None]
    );
    let script = &plan.permission_scopes[0].permissions.required;
    let package = &plan.permission_scopes[1].permissions.required;
    assert!(plan.author_capabilities.contains(&PermissionV1::Command {
        program: "curl".to_string()
    }));
    assert!(!package.contains(&PermissionV1::Command {
        program: "curl".to_string()
    }));
    assert!(package.contains(&PermissionV1::Command {
        program: "apt-get".to_string()
    }));
    assert!(package.contains(&PermissionV1::Administrator));
    assert!(package.contains(&PermissionV1::Network {
        scope: NetworkScopeV1::Any
    }));
    let runtime_write = PermissionV1::Filesystem {
        access: FilesystemAccessV1::Write,
        path: "shine:runtime/sys/ubuntu".to_string(),
    };
    assert!(!script.contains(&runtime_write));
    assert!(
        plan.permission_scopes[2]
            .permissions
            .required
            .contains(&runtime_write)
    );
    assert_eq!(
        PermissionSetV1::new(
            plan.permission_scopes.iter().flat_map(|scope| scope
                .permissions
                .required
                .iter()
                .cloned())
        ),
        plan.permissions.required
    );
    let json = serde_json::to_string(&plan).unwrap();
    assert!(!json.contains("private-proxy-value"));
    assert_eq!(serde_json::from_str::<PlanV1>(&json).unwrap(), plan);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let mut changed = plan.clone();
    changed.permission_scopes.swap(0, 1);
    assert!(approval.validate(&changed).is_err());
    assert!(
        host.operations()
            .iter()
            .all(|operation| matches!(operation, crate::runtime::HostOperation::Read(_)))
    );
}

#[tokio::test]
async fn sys_bootstrap_plan_detects_an_executable_command_symlink() {
    let (runtime, host) = bootstrap_observation_runtime(bootstrap_command_snapshot());
    let target = runtime.context().home_dir.join("bin/tool-target");
    let other_target = runtime.context().home_dir.join("bin/other-tool-target");
    let command = runtime.context().home_dir.join(".local/bin/tool");
    host.put_file_with_mode(&target, b"tool".to_vec(), 0o100755);
    host.put_file_with_mode(&other_target, b"tool".to_vec(), 0o100755);
    host.symlink(&target, &command).await.unwrap();

    let plan = runtime
        .plan_sys_bootstrap(bootstrap_request())
        .await
        .unwrap();

    assert!(
        plan.steps
            .iter()
            .any(|step| { step.target == "sys/tool" && step.action == PlanActionV1::Update })
    );
    assert!(plan.is_ready());

    host.remove_file(&command).await.unwrap();
    host.symlink(&other_target, &command).await.unwrap();
    let retargeted = runtime
        .plan_sys_bootstrap(bootstrap_request())
        .await
        .unwrap();
    assert_ne!(plan.inputs.state, retargeted.inputs.state);
}

#[tokio::test]
async fn sys_bootstrap_package_adapter_does_not_require_an_empty_declaration() {
    let runtime = runtime(bootstrap_snapshot(PresetSourceKind::External, false));
    let plan = runtime
        .plan_sys_bootstrap(bootstrap_request())
        .await
        .unwrap();
    assert!(plan.is_ready());
    assert!(plan.permissions.uncomputable_codes.is_empty());
}

#[tokio::test]
async fn sys_bootstrap_approved_execution_rejects_changed_detection_state() {
    let runtime = runtime(bootstrap_snapshot(PresetSourceKind::Embedded, true));
    let request = bootstrap_request();
    let plan = runtime.plan_sys_bootstrap(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().put_file(
        runtime.context().home_dir.join(".tool-present"),
        b"present".to_vec(),
    );
    let mut interaction = Interaction;
    let mut observer = crate::runtime::NullObserver;
    let error = runtime
        .run_sys_bootstrap_approved(request, &approval, &mut interaction, &mut observer)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Plan permission set changed after approval")
    );
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|operation| matches!(operation, crate::runtime::HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn sys_unrestricted_code_is_triggered_for_scripts_not_managed_resources() {
    let opaque = PermissionV1::OpaqueCode {
        scope: OpaqueCodeScopeV1::Unrestricted,
    };
    let script_snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "sys/ubuntu/shine.toml",
                b"version = 2\n[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[items]]\nid = 'scripted'\nlabel = 'Scripted'\ndetect = { kind = 'path', path = '$HOME/.scripted' }\ninstall = { kind = 'script', path = 'install.sh' }\n".to_vec(),
            )
            .file("sys/ubuntu/install.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let script_runtime = runtime(script_snapshot);
    let script_plan = script_runtime
        .plan_sys_bootstrap(SysBootstrapPlanRequest {
            os_id: "ubuntu".to_string(),
            item_ids: vec!["scripted".to_string()],
            sys_shell: "bash".to_string(),
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(script_plan.is_ready(), "{script_plan:?}");
    assert!(script_plan.permissions.required.contains(&opaque));

    script_runtime.host().put_file(
        script_runtime.context().home_dir.join(".scripted"),
        b"present".to_vec(),
    );
    let current_script_plan = script_runtime
        .plan_sys_bootstrap(SysBootstrapPlanRequest {
            os_id: "ubuntu".to_string(),
            item_ids: vec!["scripted".to_string()],
            sys_shell: "bash".to_string(),
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(current_script_plan.is_ready(), "{current_script_plan:?}");
    assert!(!current_script_plan.permissions.required.contains(&opaque));

    let package_snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "sys/ubuntu/shine.toml",
                b"version = 2\n[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[items]]\nid = 'package'\nlabel = 'Package'\ndetect = { kind = 'path', path = '$HOME/.package' }\ninstall = { kind = 'package', provider = 'homebrew', package = 'package' }\n".to_vec(),
            )
            .build();
    let package_plan = runtime(package_snapshot)
        .plan_sys_bootstrap(SysBootstrapPlanRequest {
            os_id: "ubuntu".to_string(),
            item_ids: vec!["package".to_string()],
            sys_shell: "bash".to_string(),
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(package_plan.is_ready(), "{package_plan:?}");
    assert!(!package_plan.permissions.required.contains(&opaque));

    let managed_plan = split_dns_runtime("ubuntu")
        .plan_managed_sys(managed_request(
            LifecycleOperation::Install,
            "ubuntu",
            Some("split-dns"),
        ))
        .await
        .unwrap();
    assert!(managed_plan.is_ready(), "{managed_plan:?}");
    assert!(!managed_plan.permissions.required.contains(&opaque));
}

#[tokio::test]
async fn sys_profile_code_classification_preserves_consumer_selection_boundaries() {
    for (integration, executable, asset) in [
        ("path = '$HOME/bin'", false, None),
        ("env = { TOOL_MODE = 'plain' }", false, None),
        ("aliases = { ll = 'ls' }", false, None),
        ("eval = ['tool', 'init']", true, None),
        ("source = 'profile/tool.sh'", true, Some("profile/tool.sh")),
        (
            "fragment = 'profile/tool.sh'",
            true,
            Some("profile/tool.sh"),
        ),
    ] {
        let manifest = format!(
            "version = 2\n[[items]]\nid = 'tool'\nlabel = 'Tool'\n\
             detect = {{ kind = 'path', path = '$HOME/.tool-present' }}\n\
             install = {{ kind = 'package', provider = 'apt', package = 'tool' }}\n\
             [[items.shell]]\nshells = ['zsh']\nphase = 'post'\n{integration}\n"
        );
        let root = std::env::temp_dir().join("shine-profile-classification-presets");
        let mut snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(&root)
            .file("sys/ubuntu/shine.toml", manifest.as_bytes().to_vec());
        if let Some(asset) = asset {
            snapshot = snapshot.file(format!("sys/ubuntu/{asset}"), b"# profile\n".to_vec());
        }
        let mut runtime = runtime(snapshot.build());
        runtime.context_mut_for_test().is_external_presets = true;
        runtime.context_mut_for_test().presets_dir = root.clone();
        runtime
            .host()
            .put_file(runtime.context().home_dir.join(".tool-present"), Vec::new());

        runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
        // Trust inspects all declarations. Review binds the selected shell.
        let requirements = runtime
            .external_code_requirements("sys/tool")
            .await
            .unwrap();
        assert_eq!(
            requirements.requirements.len(),
            usize::from(executable),
            "{integration}"
        );
        if executable {
            assert_eq!(
                requirements.requirements[0].capability,
                TrustCapabilityV1::SysProfileCode
            );
        }
        let plan = runtime
            .plan_sys_profile(SysProfilePlanRequest {
                os_id: "ubuntu".into(),
                item_id: "tool".into(),
                enabled: true,
            })
            .await
            .unwrap();
        assert_eq!(plan.is_ready(), !executable, "{integration}");
        assert_eq!(
            plan.permissions
                .required
                .contains(&PermissionV1::OpaqueCode {
                    scope: OpaqueCodeScopeV1::Unrestricted,
                }),
            executable,
            "{integration}"
        );

        // Composition keeps its enabled-item and matching-shell filters before the gate.
        let loaded = runtime.load_sys_preset("ubuntu").await.unwrap();
        let enabled = BTreeSet::from(["tool".to_string()]);
        runtime
            .preflight_composed_sys_profile("ubuntu", &loaded, &enabled, "bash")
            .await
            .unwrap();
        runtime
            .preflight_composed_sys_profile("ubuntu", &loaded, &BTreeSet::new(), "zsh")
            .await
            .unwrap();
        let matching = runtime
            .preflight_composed_sys_profile("ubuntu", &loaded, &enabled, "zsh")
            .await;
        assert_eq!(matching.is_err(), executable, "{integration}: {matching:?}");

        // Packing classifies the full declaration without a runtime shell or enabled set.
        runtime
            .host()
            .put_file(root.join("sys/ubuntu/shine.toml"), manifest.into_bytes());
        if let Some(asset) = asset {
            runtime
                .host()
                .put_file(root.join("sys/ubuntu").join(asset), b"# profile\n".to_vec());
        }
        let bundle =
            crate::runtime::pack_preset_path(runtime.host(), &root, Path::new("sys/ubuntu")).await;
        assert!(bundle.report.valid, "{integration}: {:?}", bundle.report);
        assert_eq!(bundle.report.unisolated_code, executable, "{integration}");
        assert!(
            runtime
                .host()
                .operations()
                .iter()
                .all(|op| matches!(op, HostOperation::Read(_)))
        );
    }
}

#[tokio::test]
async fn sys_profile_plan_is_observation_only_and_rejects_changed_shell_state() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
permissions = { schema_version = 1 }
detect = { kind = 'path', path = '$HOME/.tool-present' }
install = { kind = 'package', provider = 'homebrew', package = 'tool' }
[[items.shell]]
shells = ['zsh']
phase = 'post'
path = '$HOME/.tool/bin'
"#
            .to_vec(),
        )
        .build();
    let mut runtime = runtime(snapshot);
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    runtime.host().put_file(
        runtime.context().home_dir.join(".tool-present"),
        b"present".to_vec(),
    );
    let request = SysProfilePlanRequest {
        os_id: "ubuntu".to_string(),
        item_id: "tool".to_string(),
        enabled: true,
    };

    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    assert_eq!(plan.operation, PlanOperationV1::SysProfileEnable);
    assert!(plan.is_ready());
    let disable = runtime
        .plan_sys_profile(SysProfilePlanRequest {
            enabled: false,
            ..request.clone()
        })
        .await
        .unwrap();
    assert_eq!(disable.operation, PlanOperationV1::SysProfileDisable);
    assert!(disable.is_ready());
    assert!(
        runtime
            .host()
            .operations()
            .iter()
            .all(|operation| matches!(operation, crate::runtime::HostOperation::Read(_)))
    );

    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().put_file(
        runtime.context().home_dir.join(".zshrc"),
        b"user change".to_vec(),
    );
    let error = runtime
        .set_sys_profile_approved(request, &approval)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Plan changed"));
    assert!(
        !runtime.host().operations().iter().any(|operation| matches!(
            operation,
            crate::runtime::HostOperation::Write(_)
                | crate::runtime::HostOperation::Remove(_)
                | crate::runtime::HostOperation::Run { .. }
        ))
    );
}

fn profile_toggle_fixture() -> (CoreRuntime<InMemoryHost>, SysProfilePlanRequest) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
permissions = { schema_version = 1 }
detect = { kind = 'path', path = '$HOME/.tool-present' }
install = { kind = 'package', provider = 'homebrew', package = 'tool' }
[[items.shell]]
shells = ['bash', 'zsh']
phase = 'post'
path = '$HOME/.tool/bin'
"#
            .to_vec(),
        )
        .build();
    let mut runtime = runtime(snapshot);
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Bash;
    runtime.host().put_file(
        runtime.context().home_dir.join(".tool-present"),
        b"present".to_vec(),
    );
    let request = SysProfilePlanRequest {
        os_id: "ubuntu".to_string(),
        item_id: "tool".to_string(),
        enabled: true,
    };
    (runtime, request)
}

#[tokio::test]
async fn sys_profile_writers_reject_incompatible_targets_before_effects() {
    use crate::runtime::{NullObserver, ShellType};
    let (mut runtime, toggle) = profile_toggle_fixture();
    let bootstrap = bootstrap_request();
    let approval = PlanApprovalV1::for_reviewed_plan(
        &runtime.plan_sys_bootstrap(bootstrap.clone()).await.unwrap(),
    )
    .unwrap();
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "ubuntu".into(),
    };
    for (platform, shell) in [
        (RuntimePlatform::Linux, ShellType::PowerShell),
        (RuntimePlatform::Macos, ShellType::Zsh),
        (RuntimePlatform::Windows, ShellType::PowerShell),
    ] {
        let context = runtime.context_mut_for_test();
        context.platform = platform;
        context.shell = shell;
        let request = SysBootstrapPlanRequest {
            sys_shell: <&str>::from(shell).into(),
            ..bootstrap.clone()
        };
        for error in [
            runtime.plan_sys_init(init.clone()).await.unwrap_err(),
            runtime.plan_sys_profile(toggle.clone()).await.unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains(&format!("ubuntu/{}", <&str>::from(shell)))
                    || error.to_string().contains("no integration"),
                "{error:#}"
            );
        }
        // An explicit software-only selection cannot use a previous Shell approval.
        if shell == ShellType::Zsh {
            assert!(runtime.plan_sys_bootstrap(request.clone()).await.is_err());
        }
        assert!(
            runtime
                .run_sys_bootstrap_approved(
                    request,
                    &approval,
                    &mut NoAdminInteraction,
                    &mut NullObserver
                )
                .await
                .is_err()
        );
    }
    // Even two supported Linux shells would compose and load different startup files.
    let context = runtime.context_mut_for_test();
    context.platform = RuntimePlatform::Linux;
    context.shell = ShellType::Zsh;
    let error = runtime.plan_sys_bootstrap(bootstrap).await.unwrap_err();
    assert!(error.to_string().contains("captured shell"), "{error:#}");
    assert!(runtime.host().operations().iter().all(|op| matches!(
        op,
        HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
    )));
}

#[tokio::test]
async fn f18_sys_windows_profile_restores_original_bytes_without_unix_mode() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/windows/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
permissions = { schema_version = 1 }
detect = { kind = 'path', path = '$HOME/.tool-present' }
install = { kind = 'package', provider = 'winget', package = 'tool' }
[[items.shell]]
shells = ['powershell']
phase = 'post'
path = '$HOME/.tool/bin'
"#
            .to_vec(),
        )
        .build();
    let mut rt = runtime(snapshot);
    let context = rt.context_mut_for_test();
    context.platform = RuntimePlatform::Windows;
    context.shell = crate::runtime::ShellType::PowerShell;
    let home = context.home_dir.clone();
    let host = rt.host();
    host.put_file(home.join(".tool-present"), b"yes".to_vec());
    let [profile, personal] = ["PowerShell", "WindowsPowerShell"].map(|folder| {
        home.join("Documents")
            .join(folder)
            .join("Microsoft.PowerShell_profile.ps1")
    });
    let original = b"# original without trailing newline";
    for path in [&profile, &personal] {
        host.put_file(path, original.to_vec());
        host.omit_unix_mode(path);
    }
    let request = SysProfilePlanRequest {
        os_id: "windows".into(),
        item_id: "tool".into(),
        enabled: true,
    };
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    host.fail_write_after(rt.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        rt.set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    let mut edited = host.read(&personal).await.unwrap();
    edited.extend_from_slice(b"\n# later edit\n");
    host.put_file(&personal, edited);
    for path in [&profile, &personal] {
        host.omit_unix_mode(path);
        assert_eq!(
            host.read(&crate::action::managed_file_rollback_path(path))
                .await
                .unwrap(),
            original
        );
    }
    recover_pending_sys_operation(&rt).await;
    assert_eq!(host.read(&profile).await.unwrap(), original);
    assert!(
        host.read(&personal)
            .await
            .unwrap()
            .ends_with(b"# later edit\n")
    );
}

#[tokio::test]
async fn f18_sys_profile_mode_only_change_restores_exact_bytes() {
    let (rt, request) = profile_toggle_fixture();
    let host = rt.host();
    let path = rt.context().home_dir.join(".bashrc");
    let original = b"# original without trailing newline";
    host.put_file_with_mode(&path, original.to_vec(), 0o100644);
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    host.fail_write_after(rt.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        rt.set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    assert_ne!(host.read(&path).await.unwrap(), original);
    assert_eq!(
        host.metadata(&path).await.unwrap().unix_mode,
        Some(0o100644)
    );
    host.set_mode(&path, 0o100600).await.unwrap();
    recover_pending_sys_operation(&rt).await;
    assert_eq!(
        host.metadata(&path).await.unwrap().unix_mode,
        Some(0o100600)
    );
    assert_eq!(host.read(&path).await.unwrap(), original);
}

#[tokio::test]
async fn sys_profile_recovery_restores_owned_blocks_and_preserves_later_user_edits() {
    let (mut runtime, request) = profile_toggle_fixture();
    let profile = runtime.context().home_dir.join(".bashrc");
    runtime.context_mut_for_test().shell_config_paths = vec![profile.clone()];
    runtime.host().put_file(
        &profile,
        b"# >>> shine ubuntu sys pre >>>\nuser command\n".to_vec(),
    );
    let error = runtime.plan_sys_profile(request.clone()).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("incomplete Sys profile block"),
        "{error:#}"
    );
    runtime.host().put_file(&profile, b"before\n".to_vec());
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.target == "sys/profile"
            && step
                .diagnostic_codes
                .contains(&"sys_profile_block_transaction".to_string())
            && step
                .diagnostic_codes
                .contains(&"sys_profile_script_recovery_unsupported".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        runtime
            .set_sys_profile_approved(request, &approval)
            .await
            .is_err()
    );
    // A pending Sys transaction reserves the startup path before its receipt exists.
    let completion = runtime.install_shell_completion(false).await.unwrap_err();
    assert!(completion.to_string().contains("Sys"), "{completion:#}");
    let interrupted = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
    assert!(interrupted.contains("shine ubuntu sys post"));
    runtime.host().put_file_with_mode(
        &profile,
        format!("{interrupted}\nuser-after-interruption\n").into_bytes(),
        0o100600,
    );

    // Another Sys item can acquire a claim while the profile journal awaits recovery.
    let previous_manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    let mut competing = previous_manifest.clone();
    let (_, _, mut owner) = installed_managed_file_without_preset();
    let Some(SystemReceipt::ManagedFile(file)) = &mut owner.receipt else {
        unreachable!()
    };
    file.destination = crate::action::managed_file_rollback_path(&profile);
    competing.entries.push(owner);
    competing
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let blocked = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(!blocked.is_ready());
    previous_manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();

    let recovery_plan = runtime.plan_sys_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::Sys, true).await;
    assert!(recovery_plan.is_ready());
    frontend_recover(
        &runtime,
        crate::frontend::ReviewRequest::SysRecovery,
        &recovery_plan,
    )
    .await;
    let restored = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
    assert!(restored.contains("before"));
    assert!(restored.contains("user-after-interruption"));
    assert_eq!(
        runtime.host().metadata(&profile).await.unwrap().unix_mode,
        Some(0o100600)
    );
    assert!(!restored.contains("shine ubuntu sys post"));
    assert!(
        SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

#[tokio::test]
async fn bulk_managed_sys_upgrade_plans_recorded_items_without_requiring_profiles() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'enabled'
label = 'Enabled'
mode = 'managed'
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
[[items]]
id = 'disabled'
label = 'Disabled'
mode = 'managed'
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
[[items]]
id = 'available'
label = 'Unrecorded'
mode = 'managed'
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
"#
            .to_vec(),
        )
        .file("sys/ubuntu/enabled.txt", b"enabled".to_vec())
        .file("sys/ubuntu/disabled.txt", b"disabled".to_vec())
        .file("sys/ubuntu/available.txt", b"available".to_vec())
        .build();
    let mut runtime = runtime(snapshot);
    runtime.context_mut_for_test().env.extend([
        ("DOMAIN".into(), "corp.test".into()),
        ("SERVERS".into(), "10.0.0.53".into()),
    ]);
    let entry = |item_id: &str, profile_enabled: bool| SysRunEntry {
        os_id: "ubuntu".to_string(),
        item_id: item_id.to_string(),
        label: item_id.to_string(),
        status: crate::runtime::SysItemStatus::Installed,
        detail: String::new(),
        updated_at: "1".to_string(),
        managed: true,
        profile_enabled,
        receipt: None,
    };
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        toml::to_string(&SysRunManifest {
            schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
            entries: vec![entry("enabled", true), entry("disabled", false)],
        })
        .unwrap()
        .into_bytes(),
    );

    let plan = runtime
        .plan_managed_sys(managed_request(LifecycleOperation::Upgrade, "ubuntu", None))
        .await
        .unwrap();
    assert!(plan.steps.iter().any(|step| step.target == "sys/enabled"));
    assert!(plan.steps.iter().any(|step| step.target == "sys/disabled"));
    assert!(!plan.steps.iter().any(|step| step.target == "sys/available"));
    assert!(!plan.is_converged_upgrade());

    let disabled = managed_request(LifecycleOperation::Upgrade, "ubuntu", Some("disabled"));
    let selected = runtime.plan_managed_sys(disabled.clone()).await.unwrap();
    assert!(
        selected
            .steps
            .iter()
            .any(|step| step.target == "sys/disabled")
    );
    assert!(
        !selected
            .steps
            .iter()
            .any(|step| step.target == "sys/enabled")
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&selected).unwrap();
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        b"schema_version=1\nentries=[]\n".to_vec(),
    );
    let err = runtime
        .run_managed_sys_approved(
            disabled,
            &approval,
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("shine sys enable disabled"),
        "{err:#}"
    );
    assert!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".config/disabled.txt"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn managed_sys_upgrade_refuses_first_install_in_plan_and_preview() {
    use crate::runtime::{SysManagedAction, SysManagedRequest};
    let runtime = split_dns_runtime("ubuntu");
    let request = managed_request(LifecycleOperation::Upgrade, "ubuntu", Some("split-dns"));
    let error = runtime.plan_managed_sys(request).await.unwrap_err();
    assert!(
        error.to_string().contains("shine sys enable split-dns"),
        "{error:#}"
    );
    let error = runtime
        .preview_managed_sys(
            SysManagedRequest {
                os_id: "ubuntu".into(),
                target: Some("split-dns".into()),
                action: SysManagedAction::Apply,
                operation: LifecycleOperation::Upgrade,
                dry_run: true,
            },
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("shine sys enable split-dns"),
        "{error:#}"
    );
    assert!(
        runtime
            .host()
            .operations()
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    let (missing, _, _) = installed_managed_file_without_preset();
    let error = missing
        .plan_managed_sys(managed_request(
            LifecycleOperation::Upgrade,
            "test",
            Some("managed"),
        ))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("managed-file"), "{error:#}");
}

fn split_dns_runtime(os_id: &str) -> CoreRuntime<InMemoryHost> {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                format!("sys/{os_id}/shine.toml"),
                br#"version = 2
[[items]]
id = 'split-dns'
label = 'Split DNS'
mode = 'managed'
driver = 'split-dns'
requires_admin = true
required_env = ['PRIVATE_DNS_DOMAIN', 'PRIVATE_DNS_SERVERS']
permissions = { schema_version = 1, administrator = true, environment = [{ name = 'PRIVATE_DNS_DOMAIN', sensitivity = 'plain' }, { name = 'PRIVATE_DNS_SERVERS', sensitivity = 'plain' }], system = [{ capability = 'split-dns', resource = 'private-domain' }] }
[items.config]
domain_env = 'PRIVATE_DNS_DOMAIN'
servers_env = 'PRIVATE_DNS_SERVERS'
"#
                .to_vec(),
            )
            .build();
    let mut runtime = runtime(snapshot);
    runtime.context_mut_for_test().env.extend([
        ("PRIVATE_DNS_DOMAIN".into(), "corp.test".into()),
        ("PRIVATE_DNS_SERVERS".into(), "10.0.0.53".into()),
    ]);
    runtime
}

pub(super) fn installed_managed_file_without_preset()
-> (CoreRuntime<InMemoryHost>, PathBuf, SysRunEntry) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/placeholder/file", b"placeholder".to_vec())
        .build();
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/managed.txt");
    runtime.host().put_file(&destination, b"managed".to_vec());
    let previous_entry = SysRunEntry {
        os_id: "test".to_string(),
        item_id: "managed".to_string(),
        label: "Managed".to_string(),
        status: crate::runtime::SysItemStatus::Installed,
        detail: String::new(),
        updated_at: "1".to_string(),
        managed: true,
        profile_enabled: false,
        receipt: Some(SystemReceipt::ManagedFile(
            crate::runtime::ManagedFileReceipt {
                version: crate::runtime::RECEIPT_VERSION,
                destination: destination.clone(),
                backup: None,
                content_hash: crate::install::hash_content(b"managed"),
                privileged: false,
                restart_hint: None,
            },
        )),
    };
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        toml::to_string(&SysRunManifest {
            schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
            entries: vec![previous_entry.clone()],
        })
        .unwrap()
        .into_bytes(),
    );
    (runtime, destination, previous_entry)
}

async fn interrupt_sys_manifest_write(
    runtime: &CoreRuntime<InMemoryHost>,
    request: SysManagedPlanRequest,
    plan: &PlanV1,
) {
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 0);
    let mut observer = crate::runtime::NullObserver;
    assert!(
        runtime
            .run_managed_sys_approved(request, &approval, &mut Interaction, &mut observer)
            .await
            .is_err()
    );
}

async fn recover_pending_sys_operation(
    runtime: &CoreRuntime<InMemoryHost>,
) -> crate::runtime::SysRecoveryReportV1 {
    let recovery_plan = runtime.plan_sys_operation_recovery().await.unwrap();
    assert_frontend_journal(runtime, crate::frontend::CapabilityKindV1::Sys, true).await;
    assert!(recovery_plan.is_ready());
    let recovery_approval = PlanApprovalV1::for_reviewed_plan(&recovery_plan).unwrap();
    runtime
        .recover_sys_operation_approved(&recovery_approval)
        .await
        .unwrap()
}

#[tokio::test]
async fn f18_sys_recovery_rechecks_approval_after_privileged_lock_wait() {
    for changed in [
        crate::runtime::SYS_OPERATION_JOURNAL_FILE,
        "sys-manifest.toml",
    ] {
        let (runtime, destination, _) = installed_managed_file_without_preset();
        let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
        let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
        interrupt_sys_manifest_write(&runtime, request, &plan).await;
        let host = runtime.host();
        let rollback = crate::action::managed_file_rollback_path(&destination);
        let root = &runtime.context().shine_dir;
        let journal = root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
        let manifest = root.join("sys-manifest.toml");
        let plan = runtime.plan_sys_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let guard = host.acquire_privileged_operation().await.unwrap();
        let pending = runtime.recover_sys_operation_approved(&approval);
        tokio::pin!(pending);
        assert!(
            crate::runtime::tests::poll_once(pending.as_mut())
                .await
                .is_pending()
        );

        // Keep both the receipt boundary and the resource assessment valid.
        let path = root.join(changed);
        let mut bytes = host.read(&path).await.unwrap();
        bytes.extend_from_slice(b"\n# edited during lock wait\n");
        host.put_file(path, bytes);
        let evidence = host.read(&journal).await.unwrap();
        let receipts = host.read(&manifest).await.unwrap();
        drop(guard);
        let error = pending.await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<crate::plan::PlanApprovalError>(),
            Some(&crate::plan::PlanApprovalError::PlanChanged),
            "{changed}: {error:#}"
        );
        assert_eq!(host.read(&journal).await.unwrap(), evidence);
        assert_eq!(host.read(&manifest).await.unwrap(), receipts);
        assert_eq!(host.read(&rollback).await.unwrap(), b"managed");
        assert!(host.read(&destination).await.unwrap_err().is_not_found());

        recover_pending_sys_operation(&runtime).await;
        assert_eq!(host.read(&destination).await.unwrap(), b"managed");
        assert!(host.read(&rollback).await.unwrap_err().is_not_found());
        assert!(host.read(&journal).await.unwrap_err().is_not_found());
    }
}

#[tokio::test]
async fn f18_sys_save_during_receipt_repair_preserves_files_and_journal() {
    let (runtime, destination, previous) = installed_managed_file_without_preset();
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    let host = runtime.host();
    let root = &runtime.context().shine_dir;
    let journal = root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let rollback = crate::action::managed_file_rollback_path(&destination);
    host.fail_write_after(&journal, 2);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    assert!(
        runtime
            .run_managed_sys_approved(
                request,
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver
            )
            .await
            .is_err()
    );
    assert!(
        runtime
            .inspect_sys_run_manifest()
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let evidence = host.read(&journal).await.unwrap();
    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    host.save_after_write(
        &root.join("sys-manifest.toml"),
        &destination,
        b"new user save",
    );
    let error = runtime
        .recover_sys_operation_approved(&approval)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_eq!(host.read(&destination).await.unwrap(), b"new user save");
    assert_eq!(host.read(&rollback).await.unwrap(), b"managed");
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    assert_eq!(
        runtime.inspect_sys_run_manifest().await.unwrap().entries,
        vec![previous]
    );
    assert!(
        !runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    host.remove_file(&destination).await.unwrap();
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(host.read(&destination).await.unwrap(), b"managed");
}

#[tokio::test]
async fn f18_sys_recovery_rechecks_locked_manifest_before_rollback() {
    let (runtime, destination, _) = installed_managed_file_without_preset();
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    let root = &runtime.context().shine_dir;
    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    crate::runtime::tests::assert_recovery_rechecks_manifest(
        runtime.host(),
        &root.join("sys-manifest.toml"),
        &root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE),
        runtime.recover_sys_operation_approved(&approval),
    )
    .await;
    let rollback = crate::action::managed_file_rollback_path(&destination);
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
}

#[tokio::test]
async fn f18_recovery_manifest_errors_omit_foreign_app_receipts() {
    let (runtime, _, _) = installed_managed_file_without_preset();
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    assert!(
        runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    let path = runtime.context().shine_dir.join("app-manifest.toml");
    let damaged = b"PRIVATE_CANARY = [bad]";
    runtime.host().put_file(&path, damaged.to_vec());
    let error = runtime.plan_sys_operation_recovery().await.unwrap_err();
    assert!(!format!("{error:?}").contains("PRIVATE_CANARY"));
    assert_eq!(runtime.host().read(&path).await.unwrap(), damaged);
}

#[tokio::test]
async fn managed_sys_manifest_failure_restores_file_and_receipt_on_explicit_recovery() {
    let (runtime, destination, previous_entry) = installed_managed_file_without_preset();
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    assert!(
        plan.steps
            .iter()
            .any(|step| step.action == PlanActionV1::Remove)
    );
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    assert!(runtime.host().read(&journal).await.is_ok());

    let evidence = runtime.host().read(&journal).await.unwrap();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_sys_operation_recovery().await.unwrap())
            .unwrap();
    let mirror = runtime.context().shine_dir.join("overlay/sub");
    runtime.host().create_dir_all(&mirror).await.unwrap();
    let parent = destination.parent().unwrap();
    runtime.host().symlink(&mirror, parent).await.unwrap();
    let start = runtime.host().operations().len();
    assert!(
        !runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    assert!(
        runtime
            .recover_sys_operation_approved(&approval)
            .await
            .is_err()
    );
    assert!(
        runtime.host().operations()[start..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    assert_eq!(runtime.host().read(&journal).await.unwrap(), evidence);
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
    runtime.host().remove_file(parent).await.unwrap();
    runtime.host().create_dir_all(parent).await.unwrap();

    // An older receipt from another item can own the absent destination or the rollback.
    let mut manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    for claimed in [&destination, &rollback] {
        let mut other = previous_entry.clone();
        other.item_id = "other".into();
        let Some(SystemReceipt::ManagedFile(file)) = &mut other.receipt else {
            unreachable!()
        };
        file.destination = claimed.clone();
        manifest.entries.push(other);
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let blocked = runtime.plan_sys_operation_recovery().await.unwrap();
        assert!(!blocked.is_ready());
        assert!(runtime.host().read(&destination).await.is_err());
        assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
        manifest.entries.pop();
    }
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let report = recover_pending_sys_operation(&runtime).await;
    assert!(!report.review_profile_scripts);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_eq!(manifest.entries, vec![previous_entry]);
}

pub(super) async fn interrupted_split_dns_install() -> (CoreRuntime<InMemoryHost>, PathBuf) {
    let runtime = split_dns_runtime("macos");
    let request = managed_request(LifecycleOperation::Install, "macos", Some("split-dns"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    let receipt = split_dns_receipt(&crate::runtime::SplitDnsDomainRequest {
        os_id: "macos".to_string(),
        item_id: "split-dns".to_string(),
        domain: "corp.test".to_string(),
        servers: "10.0.0.53".to_string(),
        dry_run: false,
    })
    .unwrap();
    let resource = PathBuf::from(receipt.resource);
    assert!(runtime.host().read(&resource).await.is_ok());
    (runtime, resource)
}

#[tokio::test]
async fn f18_sys_recovery_rejects_future_nested_receipts() {
    let (runtime, resource) = interrupted_split_dns_install().await;
    let host = runtime.host();
    let root = &runtime.context().shine_dir;
    let journal = root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let original = host.read(&journal).await.unwrap();
    let contents = host.read(&resource).await.unwrap();
    let mut future: serde_json::Value = toml::from_slice(&original).unwrap();
    let supported = serde_json::from_value(future["receipt"]["desired"].clone()).unwrap();
    future["receipt"]["desired"]["receipt"]["version"] = 999.into();
    let entry = future["receipt"]["desired"].clone();
    let mut manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    let incomplete = RecoveryCheck::Incomplete {
        journal_seen: true,
        reason: RecoveryIssue::Evidence,
    };
    for side in ["desired", "previous"] {
        future["receipt"] = serde_json::json!({ (side): entry });
        let bytes = toml::to_string(&future).unwrap().into_bytes();
        host.put_file(&journal, bytes.clone());
        assert!(
            crate::runtime::check_migration_journal(
                crate::runtime::SYS_OPERATION_JOURNAL_FILE,
                &bytes,
                |_| Ok(())
            )
            .is_err()
        );
        assert_eq!(recovery_checks(&runtime).await.sys, incomplete, "{side}");
        let error = runtime.plan_sys_operation_recovery().await.unwrap_err();
        assert!(
            error.to_string().contains("receipt version 999"),
            "{error:#}"
        );
        assert_eq!(host.read(&journal).await.unwrap(), bytes);
    }
    host.put_file(&journal, original.clone());
    manifest
        .entries
        .push(serde_json::from_value(entry).unwrap());
    manifest.save(host, root).await.unwrap();
    assert_eq!(recovery_checks(&runtime).await.sys, incomplete);
    assert!(runtime.plan_sys_operation_recovery().await.is_err());
    // Rollback replaces every record for the item. A matching first row
    // must not hide a second receipt that would be discarded.
    manifest.entries.insert(0, supported);
    manifest.save(host, root).await.unwrap();
    assert_eq!(recovery_checks(&runtime).await.sys, incomplete);
    assert!(runtime.plan_sys_operation_recovery().await.is_err());
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
    manifest.entries.remove(0);
    assert_eq!(host.read(&journal).await.unwrap(), original);
    assert_eq!(host.read(&resource).await.unwrap(), contents);

    // The same version on an unrelated script receipt does not own this file.
    let other = &mut manifest.entries[0];
    other.item_id = "other".to_owned();
    other.receipt = Some(SystemReceipt::Script { version: 999 });
    manifest.save(host, root).await.unwrap();
    assert_eq!(recovery_checks(&runtime).await.sys, RecoveryCheck::Ready);
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
}

#[tokio::test]
async fn f18_file_only_dns_check_never_runs_a_native_provider() {
    let runtime = split_dns_runtime("windows");
    let request = managed_request(LifecycleOperation::Install, "windows", Some("split-dns"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    assert!(
        runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    assert_eq!(
        recovery_checks(&runtime).await.sys,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::NativeDns,
        }
    );
    let (runtime, _) = interrupted_split_dns_install().await;
    assert_eq!(recovery_checks(&runtime).await.sys, RecoveryCheck::Ready);
}

#[tokio::test]
async fn f18_sys_ubuntu_dns_retry_requires_manual_service_check() {
    let mut rt = split_dns_runtime("ubuntu");
    let req = managed_request(LifecycleOperation::Install, "ubuntu", Some("split-dns"));
    let plan = rt.plan_managed_sys(req.clone()).await.unwrap();
    rt.run_managed_sys_approved(
        req.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        &mut Interaction,
        &mut crate::runtime::NullObserver,
    )
    .await
    .unwrap();
    let file = Path::new("/etc/systemd/resolved.conf.d/shine-split-dns-split-dns.conf");
    let journal = rt
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let original = rt.host().read(file).await.unwrap();
    rt.context_mut_for_test()
        .env
        .insert("PRIVATE_DNS_SERVERS".into(), "10.0.0.54".into());
    let plan = rt.plan_managed_sys(req.clone()).await.unwrap();
    interrupt_sys_manifest_write(&rt, req, &plan).await;
    let host = rt.host();
    assert_ne!(host.read(file).await.unwrap(), original);
    let evidence = host.read(&journal).await.unwrap();
    let plan = rt.plan_sys_operation_recovery().await.unwrap();
    host.fail_next_resolved_restart();
    let error = rt
        .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap_err();
    assert_eq!(host.read(file).await.unwrap(), original);
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    let since = host.operations().len();
    let retry = rt.plan_sys_operation_recovery().await.unwrap();
    assert!(
        !retry
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let report = recover_pending_sys_operation(&rt).await;
    assert!(report.verify_systemd_resolved);
    assert!(!report.review_profile_scripts);
    assert_eq!(report.summary, crate::runtime::RecoverySummary::default());
    assert!(host.metadata(&journal).await.is_err());
    assert!(!host.operations()[since..].iter().any(|op| matches!(
        op,
        HostOperation::ApplySplitDns { .. } | HostOperation::RemoveSplitDns { .. }
    )));
    assert!(
        format!("{error:#}").contains("resolvectl status"),
        "{error:#}"
    );
}

#[tokio::test]
async fn f18_sys_dns_save_during_receipt_repair_preserves_configuration() {
    for (os, path) in [
        ("macos", "/etc/resolver/corp.test"),
        (
            "ubuntu",
            "/etc/systemd/resolved.conf.d/shine-split-dns-split-dns.conf",
        ),
    ] {
        let runtime = split_dns_runtime(os);
        let host = runtime.host();
        let path = Path::new(path);
        let root = &runtime.context().shine_dir;
        let journal = root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
        let run = async |op| {
            let req = managed_request(op, os, Some("split-dns"));
            let plan = runtime.plan_managed_sys(req.clone()).await.unwrap();
            runtime
                .run_managed_sys_approved(
                    req,
                    &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
                    &mut Interaction,
                    &mut crate::runtime::NullObserver,
                )
                .await
        };
        run(LifecycleOperation::Install).await.unwrap();
        let original = host.read(path).await.unwrap();
        host.fail_write_after(&journal, 2);
        run(LifecycleOperation::Uninstall).await.unwrap_err();
        assert!(
            runtime
                .inspect_sys_run_manifest()
                .await
                .unwrap()
                .entries
                .is_empty()
        );
        let evidence = host.read(&journal).await.unwrap();
        let plan = runtime.plan_sys_operation_recovery().await.unwrap();
        host.save_after_write(
            &root.join("sys-manifest.toml"),
            path,
            b"new DNS configuration",
        );
        runtime
            .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap_err();
        assert_eq!(host.read(path).await.unwrap(), b"new DNS configuration");
        assert_eq!(host.read(&journal).await.unwrap(), evidence);
        assert!(
            !runtime
                .plan_sys_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        host.remove_file(path).await.unwrap();
        let report = recover_pending_sys_operation(&runtime).await;
        assert!(!report.verify_systemd_resolved);
        assert!(!report.review_profile_scripts);
        assert_eq!(host.read(path).await.unwrap(), original);
    }
}

#[tokio::test]
async fn split_dns_manifest_failure_removes_created_resource_on_explicit_recovery() {
    let (runtime, resource) = interrupted_split_dns_install().await;
    recover_pending_sys_operation(&runtime).await;
    assert!(runtime.host().read(&resource).await.is_err());
    assert!(
        SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

// Managed-file declarations resolve these POSIX absolute paths using native path semantics.
#[cfg(unix)]
#[tokio::test]
async fn file_backed_dns_and_managed_file_cannot_claim_each_others_paths() {
    for os in ["macos", "ubuntu"] {
        let resource = if os == "macos" {
            "/etc/resolver/corp.test"
        } else {
            "/etc/systemd/resolved.conf.d/shine-split-dns-split-dns.conf"
        };
        let runtime = split_dns_runtime(os);
        record_sys_file_owner(&runtime, Path::new(resource)).await;
        let conflict = runtime
            .plan_managed_sys(managed_request(
                LifecycleOperation::Install,
                os,
                Some("split-dns"),
            ))
            .await
            .unwrap();
        assert_plan_diagnostic(&conflict, "sys_file_ownership_conflict");
        assert!(!conflict.is_ready());
    }
}

#[tokio::test]
async fn file_backed_dns_recovery_preserves_a_managed_file_backup_claim() {
    let (runtime, resource) = interrupted_split_dns_install().await;
    let (_, _, mut foreign) = installed_managed_file_without_preset();
    let Some(SystemReceipt::ManagedFile(file)) = &mut foreign.receipt else {
        unreachable!()
    };
    file.backup = Some(resource.clone());
    let mut receipts = runtime.inspect_sys_run_manifest().await.unwrap();
    receipts.upsert(foreign);
    receipts
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
    assert_plan_diagnostic(&recovery, "sys_recovery_receipt_conflict");
    assert!(!recovery.is_ready());
    assert!(runtime.host().read(&resource).await.is_ok());
}

#[tokio::test]
async fn interrupted_dns_move_recovers_when_both_exact_resolvers_are_present() {
    let mut runtime = split_dns_runtime("macos");
    let req = managed_request(LifecycleOperation::Install, "macos", Some("split-dns"));
    let plan = runtime.plan_managed_sys(req.clone()).await.unwrap();
    runtime
        .run_managed_sys_approved(
            req.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap();
    let previous = runtime.inspect_sys_run_manifest().await.unwrap();
    let old = Path::new("/etc/resolver/corp.test");
    let new = Path::new("/etc/resolver/next.test");
    let old_bytes = runtime.host().read(old).await.unwrap();
    runtime
        .context_mut_for_test()
        .env
        .insert("PRIVATE_DNS_DOMAIN".into(), "next.test".into());
    let plan = runtime.plan_managed_sys(req.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, req, &plan).await;
    let new_bytes = runtime.host().read(new).await.unwrap();
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let evidence = runtime.host().read(&journal).await.unwrap();
    let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
    runtime
        .host()
        .save_after_write(old, new, b"local DNS update");
    runtime
        .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&recovery).unwrap())
        .await
        .unwrap_err();
    assert_eq!(runtime.host().read(new).await.unwrap(), b"local DNS update");
    assert_eq!(runtime.host().read(old).await.unwrap(), old_bytes);
    assert_eq!(runtime.host().read(&journal).await.unwrap(), evidence);
    assert!(
        !runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    runtime.host().put_file(new, new_bytes.clone());
    for path in [old, new] {
        runtime
            .host()
            .put_file(path, b"changed after interruption".to_vec());
        assert!(
            !runtime
                .plan_sys_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        runtime.host().put_file(
            path,
            if path == old {
                old_bytes.clone()
            } else {
                new_bytes.clone()
            },
        );
    }
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.host().read(old).await.unwrap(), old_bytes);
    assert!(runtime.host().read(new).await.is_err());
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), previous);
}

#[tokio::test]
async fn committed_dns_move_requires_the_new_resolver_before_cleanup() {
    let mut runtime = split_dns_runtime("macos");
    let req = managed_request(LifecycleOperation::Install, "macos", Some("split-dns"));
    let old = Path::new("/etc/resolver/corp.test");
    let new = Path::new("/etc/resolver/next.test");
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    for domain in ["corp.test", "next.test"] {
        runtime
            .context_mut_for_test()
            .env
            .insert("PRIVATE_DNS_DOMAIN".into(), domain.into());
        let plan = runtime.plan_managed_sys(req.clone()).await.unwrap();
        if domain == "next.test" {
            runtime.host().fail_remove_after(&journal, 0);
        }
        let result = runtime
            .run_managed_sys_approved(
                req.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
                &mut Interaction,
                &mut crate::runtime::NullObserver,
            )
            .await;
        if domain == "next.test" {
            assert!(result.is_err());
        } else {
            result.unwrap();
        }
    }
    let receipt = runtime.inspect_sys_run_manifest().await.unwrap();
    // macOS resolver bytes depend on the item and servers; the domain selects its path.
    let bytes = runtime.host().read(new).await.unwrap();
    runtime.host().rename(new, old).await.unwrap();
    let blocked = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(!blocked.is_ready());
    assert!(runtime.host().read(&journal).await.is_ok());
    runtime.host().rename(old, new).await.unwrap();
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.host().read(new).await.unwrap(), bytes);
    assert!(runtime.host().read(old).await.is_err());
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), receipt);
}

#[tokio::test]
async fn split_dns_recovery_checks_resource_bytes_for_unrecognized_os() {
    let (runtime, resource) = interrupted_split_dns_install().await;
    // Model an admitted journal, not a newly supported installation platform.
    let journal_path = runtime
        .context()
        .shine_dir
        .join("sys-operation-journal.toml");
    let bytes = runtime.host().read(&journal_path).await.unwrap();
    let mut journal: serde_json::Value = toml::from_slice(&bytes).unwrap();
    let desired = &mut journal["action_ir"]["actions"][0]["kind"]["desired"];
    desired["os_id"] = "unrecognized".into();
    let content =
        b"# Managed by shine: split-dns:split-dns\n[Resolve]\nDNS=10.0.0.53\nDomains=~corp.test\n";
    desired["content_hash"] = crate::install::hash_content(content).into();
    journal["receipt"]["desired"]["os_id"] = "unrecognized".into();
    journal["receipt"]["desired"]["receipt"]["os_id"] = "unrecognized".into();
    journal["receipt"]["desired"]["receipt"]["content_hash"] =
        crate::install::hash_content(content).into();
    let journal_bytes = toml::to_string(&journal).unwrap().into_bytes();
    runtime
        .host()
        .put_file(&journal_path, journal_bytes.clone());
    runtime.host().put_file(&resource, content.to_vec());

    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .host()
        .put_file(&resource, b"user changed DNS".to_vec());
    let blocked = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(!blocked.is_ready());
    assert!(
        runtime
            .recover_sys_operation_approved(&approval)
            .await
            .is_err()
    );
    assert_eq!(
        runtime.host().read(&resource).await.unwrap(),
        b"user changed DNS"
    );
    assert_eq!(
        runtime.host().read(&journal_path).await.unwrap(),
        journal_bytes
    );

    runtime.host().put_file(&resource, content.to_vec());
    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .recover_sys_operation_approved(&approval)
        .await
        .unwrap();
    assert!(runtime.host().read(&resource).await.is_err());
    assert!(runtime.host().read(&journal_path).await.is_err());
}

#[tokio::test]
async fn split_dns_unrecognized_receipt_observes_native_file_content() {
    let root = std::env::temp_dir().join(format!("shine-dns-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&root).await.unwrap();
    let resource = root.join("resolver.conf");
    let base = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let runtime = CoreRuntime::new(
        crate::runtime::RealHost,
        base.context().clone(),
        base.presets().clone(),
    );
    let receipt = SystemReceipt::SplitDns(crate::runtime::SplitDnsReceipt {
        version: 1,
        os_id: "unrecognized".into(),
        item_id: "split-dns".into(),
        domain: "corp.test".into(),
        servers: vec!["10.0.0.53".into()],
        resource: resource.to_str().unwrap().into(),
        content_hash: None,
    });
    for (bytes, modified) in [
        (
            b"# Managed by shine: split-dns:split-dns\n".as_slice(),
            false,
        ),
        (b"user DNS configuration".as_slice(), true),
    ] {
        tokio::fs::write(&resource, bytes).await.unwrap();
        let mut state = StateCapture::new("sys", LifecycleOperation::Uninstall).unwrap();
        assert_eq!(
            sys_receipt_state(
                &runtime,
                &receipt,
                &mut state,
                "sys/split-dns",
                &mut ReviewedSysFiles::default()
            )
            .await
            .unwrap()
                == SysReceiptState::Modified,
            modified,
        );
        assert_eq!(tokio::fs::read(&resource).await.unwrap(), bytes);
    }
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn managed_sys_missing_env_blocks_and_admin_requirement_is_explicit() {
    let mut runtime = split_dns_runtime("ubuntu");
    runtime
        .context_mut_for_test()
        .env
        .remove("PRIVATE_DNS_DOMAIN");
    let request = managed_request(LifecycleOperation::Install, "ubuntu", Some("split-dns"));
    let missing = runtime.plan_managed_sys(request.clone()).await.unwrap();
    assert!(!missing.is_ready());
    assert!(missing.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"sys_missing_required_env".to_string())
    }));
    assert!(
        missing
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );

    runtime
        .context_mut_for_test()
        .env
        .insert("PRIVATE_DNS_DOMAIN".to_string(), "private.test".to_string());
    let ready = runtime.plan_managed_sys(request).await.unwrap();
    assert!(ready.is_ready());
    assert_ne!(missing.inputs.state, ready.inputs.state);
    assert!(
        !serde_json::to_string(&ready)
            .unwrap()
            .contains("private.test")
    );
}

#[tokio::test]
async fn windows_split_dns_domain_change_updates_one_rule_and_converges() {
    let mut runtime = split_dns_runtime("windows");
    let request = managed_request(LifecycleOperation::Install, "windows", Some("split-dns"));
    let apply = async |rt: &CoreRuntime<InMemoryHost>| {
        let plan = rt.plan_managed_sys(request.clone()).await.unwrap();
        rt.run_managed_sys_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap();
    };
    apply(&runtime).await;
    runtime
        .context_mut_for_test()
        .env
        .insert("PRIVATE_DNS_DOMAIN".into(), "next.test".into());
    let mut skip = managed_request(LifecycleOperation::Upgrade, "windows", None);
    skip.skip_admin = true;
    let saved = runtime.inspect_sys_run_manifest().await.unwrap();
    let deferred = runtime.plan_managed_sys(skip.clone()).await.unwrap();
    assert_eq!(
        deferred.steps[0].deferred_sys_code(),
        Some("sys_admin_deferred")
    );
    assert!(
        !deferred
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    runtime
        .run_managed_sys_approved(
            skip.clone(),
            &PlanApprovalV1::for_reviewed_plan(&deferred).unwrap(),
            &mut NoAdminInteraction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap();
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), saved);
    let before = runtime.host().operations().len();
    apply(&runtime).await;
    let manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    let Some(SystemReceipt::SplitDns(receipt)) = &manifest.entries[0].receipt else {
        panic!("expected an updated split DNS receipt");
    };
    assert_eq!(receipt.resource, ".next.test");
    assert!(
        runtime
            .host()
            .read(Path::new(".corp.test"))
            .await
            .unwrap_err()
            .is_not_found()
    );
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    assert_eq!(plan.steps[0].action, PlanActionV1::None);
    let current = runtime.plan_managed_sys(skip).await.unwrap();
    assert_eq!(current.steps[0].deferred_sys_code(), None);
    assert!(
        !current
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    apply(&runtime).await;
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
    let operations = runtime.host().operations();
    let changes: Vec<_> = operations[before..]
        .iter()
        .filter(|op| {
            matches!(
                op,
                HostOperation::ApplySplitDns { .. } | HostOperation::RemoveSplitDns { .. }
            )
        })
        .collect();
    assert_eq!(
        changes,
        [&HostOperation::ApplySplitDns {
            domain: "next.test".into()
        }]
    );

    runtime
        .context_mut_for_test()
        .env
        .insert("PRIVATE_DNS_DOMAIN".into(), "third.test".into());
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
    assert!(runtime.host().read(Path::new(".next.test")).await.is_ok());
    assert!(
        runtime
            .host()
            .read(Path::new(".third.test"))
            .await
            .unwrap_err()
            .is_not_found()
    );
}

#[tokio::test]
async fn windows_split_dns_failed_query_blocks_uninstall_and_keeps_receipt() {
    let base = split_dns_runtime("windows");
    let install = managed_request(LifecycleOperation::Install, "windows", Some("split-dns"));
    let plan = base.plan_managed_sys(install.clone()).await.unwrap();
    base.run_managed_sys_approved(
        install,
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        &mut Interaction,
        &mut crate::runtime::NullObserver,
    )
    .await
    .unwrap();
    let path = base.context().shine_dir.join("sys-manifest.toml");
    let receipt = base.host().read(&path).await.unwrap();
    #[cfg(unix)]
    let failed = std::os::unix::process::ExitStatusExt::from_raw(23 << 8);
    #[cfg(windows)]
    let failed = std::os::windows::process::ExitStatusExt::from_raw(23);
    // Even valid empty JSON cannot establish absence when the query failed.
    base.host()
        .put_file(".corp.test", br#"{"Rules":[]}"#.to_vec());
    let runtime = CoreRuntime::new(
        ObservationOnlyHost(base.host().clone(), failed),
        base.context().clone(),
        base.presets().clone(),
    );
    let uninstall = managed_request(LifecycleOperation::Uninstall, "windows", Some("split-dns"));
    let error = runtime.plan_managed_sys(uninstall).await.unwrap_err();
    assert!(format!("{error:#}").contains("Windows NRPT query failed"));
    assert_eq!(base.host().read(&path).await.unwrap(), receipt);
}

#[tokio::test]
async fn split_dns_plan_binds_receipt_and_live_ownership() {
    for os_id in ["macos", "windows"] {
        let base = split_dns_runtime(os_id);
        let memory = base.host().clone();
        let mut runtime = CoreRuntime::new(
            ObservationOnlyHost(memory.clone(), Default::default()),
            base.context().clone(),
            base.presets().clone(),
        );
        let receipt = split_dns_receipt(&crate::runtime::SplitDnsDomainRequest {
            os_id: os_id.to_string(),
            item_id: "split-dns".to_string(),
            domain: "corp.test".to_string(),
            servers: "10.0.0.53".to_string(),
            dry_run: true,
        })
        .unwrap();
        let resource = PathBuf::from(&receipt.resource);
        let nrpt_rules = |servers: &[&str]| {
            serde_json::json!({
                "Rules": [{
                    "Comment": "Managed by shine: split-dns:split-dns",
                    "Namespace": [receipt.resource],
                    "NameServers": servers,
                }]
            })
        };
        let current_content = if os_id == "windows" {
            serde_json::to_vec(&nrpt_rules(&["10.0.0.53"])).unwrap()
        } else {
            crate::runtime::sys::split_dns_host_request(&receipt).content
        };
        memory.put_file(&resource, current_content);
        memory.put_file(
            runtime.context().shine_dir.join("sys-manifest.toml"),
            toml::to_string(&SysRunManifest {
                schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
                entries: vec![SysRunEntry {
                    os_id: os_id.to_string(),
                    item_id: "split-dns".to_string(),
                    label: "Split DNS".to_string(),
                    status: crate::runtime::SysItemStatus::Installed,
                    detail: String::new(),
                    updated_at: "1".to_string(),
                    managed: true,
                    profile_enabled: false,
                    receipt: Some(SystemReceipt::SplitDns(receipt.clone())),
                }],
            })
            .unwrap()
            .into_bytes(),
        );
        let request = managed_request(LifecycleOperation::Install, os_id, Some("split-dns"));
        let current = runtime.plan_managed_sys(request.clone()).await.unwrap();
        assert!(current.is_ready());
        assert!(
            current
                .steps
                .iter()
                .any(|step| step.action == PlanActionV1::None)
        );

        assert!(current.permissions.required.is_empty());
        assert!(!current.author_capabilities.is_empty());

        let upgrade = runtime
            .plan_managed_sys(SysManagedPlanRequest {
                skip_admin: false,
                operation: LifecycleOperation::Upgrade,
                target: None,
                ..request.clone()
            })
            .await
            .unwrap();
        assert!(upgrade.is_converged_upgrade(), "{os_id}: {upgrade:?}");
        let removal = runtime
            .plan_managed_sys(SysManagedPlanRequest {
                skip_admin: false,
                operation: LifecycleOperation::Uninstall,
                ..request.clone()
            })
            .await
            .unwrap();
        assert_eq!(removal.steps[0].action, PlanActionV1::Remove, "{os_id}");

        runtime
            .context_mut_for_test()
            .env
            .insert("PRIVATE_DNS_SERVERS".into(), "10.0.0.54".into());
        let update = runtime.plan_managed_sys(request.clone()).await.unwrap();
        assert!(
            update
                .steps
                .iter()
                .any(|step| step.action == PlanActionV1::Update)
        );
        assert!(
            update
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
        );
        assert!(
            update
                .permissions
                .required
                .iter()
                .any(|p| matches!(p, PermissionV1::System { .. }))
        );
        assert_ne!(
            current.fingerprint().unwrap(),
            update.fingerprint().unwrap()
        );
        runtime
            .context_mut_for_test()
            .env
            .insert("PRIVATE_DNS_SERVERS".into(), "10.0.0.53".into());

        if os_id == "windows" {
            // An owned rule with changed servers still needs reconciliation; a matching
            // receipt alone cannot make the live resource current.
            memory.put_file(
                &resource,
                serde_json::to_vec(&nrpt_rules(&["10.0.0.54"])).unwrap(),
            );
            let drifted = runtime.plan_managed_sys(request.clone()).await.unwrap();
            assert_eq!(drifted.steps[0].action, PlanActionV1::Update);
            assert_ne!(current.inputs.state, drifted.inputs.state);
            let loaded = runtime.load_sys_preset(os_id).await.unwrap();
            let dns = loaded
                .manifest
                .items
                .iter()
                .find(|i| i.id == "split-dns")
                .unwrap();
            assert_eq!(
                runtime.sys_dns_differences(os_id, dns).await.unwrap(),
                ["live server list differs"]
            );

            let rule = nrpt_rules(&["10.0.0.53"])["Rules"][0].clone();
            memory.put_file(
                &resource,
                serde_json::to_vec(&serde_json::json!({"Rules": [rule.clone(), rule]})).unwrap(),
            );
            let duplicate = runtime.plan_managed_sys(request.clone()).await.unwrap_err();
            assert!(
                duplicate
                    .to_string()
                    .contains("Ambiguous Windows NRPT ownership")
            );

            memory.put_file(&resource, br#"{"Rules": []}"#.to_vec());
            let missing = runtime.plan_managed_sys(request).await.unwrap();
            assert_eq!(missing.steps[0].action, PlanActionV1::Update);
        } else {
            memory.put_file(
                &resource,
                b"# Managed by shine: split-dns:split-dns-other\n".to_vec(),
            );
            let conflicted = runtime.plan_managed_sys(request).await.unwrap();
            assert!(conflicted.steps.iter().any(|step| {
                step.action == PlanActionV1::Preserve
                    && step
                        .diagnostic_codes
                        .contains(&"sys_resource_user_modified".to_string())
            }));
            assert_ne!(current.inputs.state, conflicted.inputs.state);
        }
        assert!(memory.operations().iter().all(|operation| matches!(
            operation,
            HostOperation::Read(_) | HostOperation::InspectSplitDns { .. }
        )));
    }
}

#[tokio::test]
async fn managed_sys_batch_receipt_failure_recovers_only_the_uncommitted_item() {
    let (runtime, _, entry) = installed_managed_file_without_preset();
    let mut manifest = SysRunManifest::default();
    for id in ["a", "b"] {
        let mut next = entry.clone();
        next.item_id = id.into();
        let Some(SystemReceipt::ManagedFile(file)) = &mut next.receipt else {
            unreachable!()
        };
        file.destination = runtime.context().home_dir.join(format!(".config/{id}.txt"));
        runtime
            .host()
            .put_file(&file.destination, b"managed".to_vec());
        manifest.entries.push(next);
    }
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let request = managed_request(LifecycleOperation::Uninstall, "test", None);
    let approval = PlanApprovalV1::for_reviewed_plan(
        &runtime.plan_managed_sys(request.clone()).await.unwrap(),
    )
    .unwrap();
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 1);
    assert!(
        runtime
            .run_managed_sys_approved(
                request.clone(),
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver
            )
            .await
            .is_err()
    );
    let a = runtime.context().home_dir.join(".config/a.txt");
    let b = runtime.context().home_dir.join(".config/b.txt");
    assert!(runtime.host().read(&a).await.is_err());
    assert!(runtime.host().read(&b).await.is_err());
    let after_failure = SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(recovery.is_ready(), "{recovery:?}");
    runtime
        .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&recovery).unwrap())
        .await
        .unwrap();
    assert!(runtime.host().read(&a).await.is_err());
    assert_eq!(runtime.host().read(&b).await.unwrap(), b"managed");
    assert_eq!(
        SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap(),
        after_failure
    );
    assert!(
        runtime
            .run_managed_sys_approved(
                request.clone(),
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver
            )
            .await
            .is_err()
    );
    let fresh = PlanApprovalV1::for_reviewed_plan(
        &runtime.plan_managed_sys(request.clone()).await.unwrap(),
    )
    .unwrap();
    runtime
        .run_managed_sys_approved(
            request,
            &fresh,
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap();
    assert!(runtime.host().read(&a).await.is_err());
    assert!(runtime.host().read(&b).await.is_err());
}

#[derive(Default)]
struct AdminResponse {
    calls: usize,
    on_grant: Option<Box<dyn FnOnce() + Send + Sync>>,
}
impl RuntimeInteraction for AdminResponse {
    fn confirm(&mut self, _: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }
    fn authorize_admin<'a>(
        &'a mut self,
        item_count: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        assert_eq!(item_count, 1);
        self.calls += 1;
        Box::pin(async move {
            if let Some(callback) = self.on_grant.take() {
                callback();
                return Ok(true);
            }
            Ok(false)
        })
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

#[tokio::test]
async fn managed_sys_preview_and_admin_refusal_preserve_current_and_receipt_only_resources() {
    for preset_present in [true, false] {
        let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
        if preset_present {
            builder = builder
                .file(
                    "sys/test/shine.toml",
                    br#"version = 2
[[items]]
id = 'managed'
label = 'Managed'
mode = 'managed'
driver = 'managed-file'
requires_admin = true
permissions = { schema_version = 1, administrator = true }
[items.config]
source = 'managed.txt'
target = '~/.config/managed.txt'
"#
                    .to_vec(),
                )
                .file("sys/test/managed.txt", b"managed".to_vec());
        }
        let runtime = runtime(builder.build());
        let destination = runtime.context().home_dir.join(".config/managed.txt");
        runtime.host().put_file(&destination, b"managed".to_vec());
        let manifest = SysRunManifest {
            schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
            entries: vec![SysRunEntry {
                os_id: "test".into(),
                item_id: "managed".into(),
                label: "Managed".into(),
                status: crate::runtime::SysItemStatus::Installed,
                detail: String::new(),
                updated_at: "1".into(),
                managed: true,
                profile_enabled: true,
                receipt: Some(SystemReceipt::ManagedFile(
                    crate::runtime::ManagedFileReceipt {
                        version: crate::runtime::RECEIPT_VERSION,
                        destination: destination.clone(),
                        backup: None,
                        content_hash: crate::install::hash_content(b"managed"),
                        privileged: true,
                        restart_hint: None,
                    },
                )),
            }],
        };
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let mut interaction = AdminResponse::default();
        let since = runtime.host().operations().len();
        let preview = runtime
            .preview_managed_sys(
                SysManagedRequest {
                    os_id: "test".into(),
                    target: Some("managed".into()),
                    action: SysManagedAction::Remove,
                    dry_run: true,
                    operation: LifecycleOperation::Uninstall,
                },
                &mut interaction,
                &mut crate::runtime::NullObserver,
            )
            .await
            .unwrap();
        assert_eq!(interaction.calls, 0);
        assert_eq!(
            preview.lifecycle.outcomes[0].status,
            crate::lifecycle::LifecycleStatus::Previewed
        );
        let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
        let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let report = runtime
            .run_managed_sys_approved(
                request.clone(),
                &approval,
                &mut interaction,
                &mut crate::runtime::NullObserver,
            )
            .await
            .unwrap();
        assert_eq!(interaction.calls, 1);
        assert_eq!(report.summary.failed, 1);
        assert_eq!(
            report.lifecycle.outcomes[0].diagnostic_codes,
            ["sys_admin_not_authorized"]
        );
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|operation| matches!(
                    operation,
                    HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
                )),
            "{:?}",
            &runtime.host().operations()[since..]
        );
        assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
        assert_eq!(
            SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap(),
            manifest
        );
        runtime
            .run_managed_sys_approved(
                request,
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver,
            )
            .await
            .unwrap();
        assert!(
            runtime
                .host()
                .metadata(&destination)
                .await
                .unwrap_err()
                .is_not_found()
        );
        assert!(
            runtime
                .inspect_sys_run_manifest()
                .await
                .unwrap()
                .entries
                .is_empty()
        );
    }
}

#[tokio::test]
async fn protected_sys_preservation_needs_no_admin_for_legacy_removal() {
    let (base, destination, mut entry) = installed_managed_file_without_preset();
    let Some(SystemReceipt::ManagedFile(file)) = &mut entry.receipt else {
        unreachable!()
    };
    file.privileged = true;
    let runtime = base;
    runtime.host().put_file(&destination, b"personal".to_vec());
    let manifest = SysRunManifest {
        schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
        entries: vec![entry],
    };
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    {
        let operation = LifecycleOperation::Uninstall;
        let request = managed_request(operation, "test", Some("managed"));
        let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
        assert_eq!(plan.steps[0].action, PlanActionV1::Preserve);
        assert_plan_diagnostic(&plan, "sys_resource_user_modified");
        assert!(
            !plan
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
        );
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let report = runtime
            .run_managed_sys_approved(
                request,
                &approval,
                &mut NoAdminInteraction,
                &mut crate::runtime::NullObserver,
            )
            .await
            .unwrap();
        assert_eq!(report.summary.failed, 1);
        assert_eq!(
            report.lifecycle.outcomes[0].diagnostic_codes,
            ["sys_resource_user_modified"]
        );
        assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
        assert_eq!(
            runtime.host().read(&destination).await.unwrap(),
            b"personal"
        );
    }
}

#[tokio::test]
async fn missing_sys_file_allows_only_receipt_removal_even_after_lock_wait() {
    for change in ["none", "file", "receipt", "rollback"] {
        let (runtime, destination, mut entry) = installed_managed_file_without_preset();
        let Some(SystemReceipt::ManagedFile(file)) = &mut entry.receipt else {
            unreachable!()
        };
        file.privileged = true;
        let mut manifest = SysRunManifest {
            schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
            entries: vec![entry],
        };
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        runtime.host().remove_file(&destination).await.unwrap();
        let request = managed_request(LifecycleOperation::Uninstall, "test", None);
        let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
        assert!(
            !plan
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
        );
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let guard = runtime.host().acquire_privileged_operation().await.unwrap();
        let mut observer = crate::runtime::NullObserver;
        let mut interaction = NoAdminInteraction;
        let pending =
            runtime.run_managed_sys_approved(request, &approval, &mut interaction, &mut observer);
        tokio::pin!(pending);
        assert!(
            crate::runtime::tests::poll_once(pending.as_mut())
                .await
                .is_pending()
        );
        if change == "file" {
            runtime.host().put_file(&destination, b"managed".to_vec());
        } else if change == "rollback" {
            runtime.host().put_file(
                crate::action::managed_file_rollback_path(&destination),
                b"pending".to_vec(),
            );
        } else if change == "receipt" {
            manifest.entries[0].label = "Changed".to_owned();
            manifest
                .save(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap();
        }
        drop(guard);
        let result = pending.await;
        if change != "none" {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("review removal again")
            );
            if change == "file" {
                assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
            }
            assert_eq!(runtime.inspect_sys_run_manifest().await.unwrap(), manifest);
        } else {
            assert_eq!(result.unwrap().summary.failed, 0);
            assert!(
                runtime
                    .inspect_sys_run_manifest()
                    .await
                    .unwrap()
                    .entries
                    .is_empty()
            );
        }
    }
}

async fn legacy_with_backup() -> (CoreRuntime<InMemoryHost>, PathBuf, PathBuf) {
    let (rt, dest, mut entry) = installed_managed_file_without_preset();
    let backup = crate::install::backup_path(&dest);
    let Some(SystemReceipt::ManagedFile(file)) = &mut entry.receipt else {
        unreachable!()
    };
    file.backup = Some(backup.clone());
    rt.host().put_file(&backup, b"original".to_vec());
    SysRunManifest {
        entries: vec![entry],
        ..Default::default()
    }
    .save(rt.host(), &rt.context().shine_dir)
    .await
    .unwrap();
    (rt, dest, backup)
}

async fn run_reviewed_sys_file(
    runtime: &CoreRuntime<InMemoryHost>,
    operation: LifecycleOperation,
) -> Result<()> {
    let request = managed_request(operation, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await?;
    let approval = PlanApprovalV1::for_reviewed_plan(&plan)?;
    runtime
        .run_managed_sys_approved(
            request,
            &approval,
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn waiting_sys_and_shell_actions_recheck_inputs_before_journal_publication() {
    for shell in [false, true] {
        let inputs = crate::runtime::tests::ChangingInputs::default();
        let runtime = if shell {
            runtime(shell_launcher_snapshot())
        } else {
            installed_managed_file_without_preset().0
        }
        .with_configuration_check(Box::new(inputs.clone()));
        let guard = runtime.host().acquire_privileged_operation().await.unwrap();
        let since = runtime.host().operations().len();
        let pending = async {
            if shell {
                let req = shell_install_request();
                let plan = runtime.plan_shells(req.clone()).await?;
                let approval = PlanApprovalV1::for_reviewed_plan(&plan)?;
                runtime.install_shells_approved(req, &approval).await?;
                Ok(())
            } else {
                run_reviewed_sys_file(&runtime, LifecycleOperation::Uninstall).await
            }
        };
        tokio::pin!(pending);
        assert!(
            crate::runtime::tests::poll_once(pending.as_mut())
                .await
                .is_pending()
        );
        inputs.invalidate();
        drop(guard);
        let error = pending.await.unwrap_err();
        assert!(
            format!("{error:#}").contains("stale test inputs"),
            "{error:#}"
        );
        for op in &runtime.host().operations()[since..] {
            assert!(
                matches!(
                    op,
                    HostOperation::Read(_)
                        | HostOperation::AcquireOperationLock(_)
                        | HostOperation::AcquirePrivilegedOperation
                ),
                "{op:?}"
            );
        }
    }
}

#[tokio::test]
async fn waiting_sys_removal_rechecks_app_ownership_before_any_effect() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime.host().put_file(&destination, b"managed".to_vec());
    record_sys_file_owner(&runtime, &destination).await;
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
    let mut interaction = Interaction;
    let mut observer = crate::runtime::NullObserver;
    let pending =
        runtime.run_managed_sys_approved(request, &approval, &mut interaction, &mut observer);
    tokio::pin!(pending);
    assert!(
        crate::runtime::tests::poll_once(pending.as_mut())
            .await
            .is_pending()
    );
    seed_static_copy_app(&runtime, b"managed", None).await;
    let since = runtime.host().operations().len();
    drop(guard);
    let error = pending.await.unwrap_err();
    assert!(error.is::<crate::plan::PlanApprovalError>(), "{error:#}");
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ))
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
}

#[tokio::test]
async fn staged_sys_backup_move_recovers_removal() {
    {
        let (runtime, dest, backup) = legacy_with_backup().await;
        let receipt = runtime.inspect_sys_run_manifest().await.unwrap();
        let rollback = crate::action::managed_file_rollback_path(&dest);
        runtime.host().fail_rename_after(&backup, &dest, 0);
        let operation = LifecycleOperation::Uninstall;
        assert!(run_reviewed_sys_file(&runtime, operation).await.is_err());
        assert!(runtime.host().read(&dest).await.is_err());
        assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
        runtime
            .host()
            .put_file_with_mode(&backup, b"original".to_vec(), 0o100600);
        assert!(
            !runtime
                .plan_sys_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        runtime.host().put_file(&backup, b"original".to_vec());
        recover_pending_sys_operation(&runtime).await;
        assert_eq!(runtime.host().read(&dest).await.unwrap(), b"managed");
        assert_eq!(runtime.host().read(&backup).await.unwrap(), b"original");
        assert!(runtime.host().read(&rollback).await.is_err());
        assert!(
            runtime
                .host()
                .read(&dest.with_file_name("moved.txt"))
                .await
                .is_err()
        );
        assert_eq!(
            runtime.inspect_sys_run_manifest().await.unwrap().entries,
            receipt.entries
        );
    }
}

#[tokio::test]
async fn f18_sys_sync_after_review_preserves_created_file() {
    let (runtime, dest, _) = installed_managed_file_without_preset();
    let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
    let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
    interrupt_sys_manifest_write(&runtime, request, &plan).await;

    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    crate::runtime::tests::assert_save_after_locked_review_stops_recovery(
        runtime.host(),
        &dest,
        b"managed",
        &journal,
        runtime.recover_sys_operation_approved(&approval),
    )
    .await;
    assert!(
        !runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    runtime.host().remove_file(&dest).await.unwrap();
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(runtime.host().read(&dest).await.unwrap(), b"managed");
}

#[tokio::test]
async fn f18_sys_cleanup_preserves_unreviewed_profile_backup() {
    let (mut rt, request) = profile_toggle_fixture();
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    rt.set_sys_profile_approved(
        request.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await
    .unwrap();
    let bash = rt.context().home_dir.join(".bashrc");
    let zsh = rt.context().home_dir.join(".zshrc");
    rt.host().put_file(&zsh, b"# personal zsh\n".to_vec());
    rt.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    let host = rt.host();
    let first = crate::action::managed_file_rollback_path(&zsh);
    let other = crate::action::managed_file_rollback_path(&bash);
    let journal = rt
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    host.fail_remove_after(&first, 0);
    assert!(
        rt.set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    let bytes = host.read(&other).await.unwrap();
    host.save_after_remove(&first, &other, &bytes);
    host.remove_file(&other).await.unwrap();
    let plan = rt.plan_sys_operation_recovery().await.unwrap();
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Remove,
                path: crate::runtime::review_path::review_path(rt.context(), &other)
            })
    );
    rt.recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap_err();
    assert_eq!(host.read(&other).await.unwrap(), bytes);
    assert!(host.metadata(&journal).await.is_ok());
    recover_pending_sys_operation(&rt).await;
    assert!(host.metadata(&other).await.is_err());
}

#[tokio::test]
async fn f18_sys_recovery_requests_admin_only_for_privileged_actions() {
    use crate::frontend::{ExecutionOptions, FrontendService, ReviewRequest};
    for admin in [true, false] {
        let (rt, resource) = if admin {
            interrupted_split_dns_install().await
        } else {
            let (rt, dest, _) = installed_managed_file_without_preset();
            let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
            let plan = rt.plan_managed_sys(request.clone()).await.unwrap();
            interrupt_sys_manifest_write(&rt, request, &plan).await;
            (rt, crate::action::managed_file_rollback_path(&dest))
        };
        let host = rt.host().clone();
        let journal = rt
            .context()
            .shine_dir
            .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
        let evidence = host.read(&journal).await.unwrap();
        let current = host.read(&resource).await.unwrap();
        let frontend = || {
            FrontendService::new(CoreRuntime::new(
                host.clone(),
                rt.context().clone(),
                rt.presets().clone(),
            ))
            .into_trusted()
        };
        let approved = frontend()
            .review(ReviewRequest::SysRecovery)
            .await
            .unwrap()
            .approve_for_automation()
            .unwrap();
        let mut interaction = AdminResponse::default();
        let result = frontend()
            .apply(
                approved,
                ExecutionOptions::default(),
                &mut crate::runtime::NullObserver,
                &mut interaction,
                &mut Vec::new(),
            )
            .await;
        assert_eq!(interaction.calls, usize::from(admin));
        if admin {
            assert!(result.is_err());
            assert_eq!(host.read(&journal).await.unwrap(), evidence);
            assert_eq!(host.read(&resource).await.unwrap(), current);
            let fresh = frontend()
                .review(ReviewRequest::SysRecovery)
                .await
                .unwrap()
                .approve_for_automation()
                .unwrap();
            frontend()
                .apply(
                    fresh,
                    ExecutionOptions::default(),
                    &mut crate::runtime::NullObserver,
                    &mut Interaction,
                    &mut Vec::new(),
                )
                .await
                .unwrap();
        } else {
            result.unwrap();
        }
        assert!(host.metadata(&journal).await.is_err());
        assert!(host.metadata(&resource).await.is_err());
    }
}

async fn interrupted_profile_switch() -> (CoreRuntime<InMemoryHost>, PathBuf, PathBuf, Vec<u8>) {
    let (mut runtime, request) = profile_toggle_fixture();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let root = runtime.context().shine_dir.clone();
    let bash = runtime.context().home_dir.join(".bashrc");
    let zsh = runtime.context().home_dir.join(".zshrc");
    let original = runtime.host().read(&bash).await.unwrap();
    runtime.host().put_file(&zsh, b"# personal zsh\n".to_vec());
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    let host = runtime.host();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    host.fail_write_after(root.join("sys-manifest.toml"), 0);
    assert!(
        runtime
            .set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    (runtime, bash, zsh, original)
}

#[tokio::test]
async fn f18_sys_profile_rechecks_all_blocks_before_cleanup() {
    for keep_blocks in [false, true] {
        let (rt, bash, zsh, original) = interrupted_profile_switch().await;
        let host = rt.host();
        let journal = rt
            .context()
            .shine_dir
            .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
        let mut later = if keep_blocks { original } else { Vec::new() };
        later.extend_from_slice(b"\n# later personal line\n");
        host.save_after_write(&zsh, &bash, &later);
        let plan = rt.plan_sys_operation_recovery().await.unwrap();
        let result = rt
            .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await;
        if keep_blocks {
            result.unwrap();
            assert_eq!(host.read(&bash).await.unwrap(), later);
        } else {
            result.unwrap_err();
            let evidence = String::from_utf8(host.read(&journal).await.unwrap()).unwrap();
            assert!(evidence.contains("restoring-profile"));
            for path in [&bash, &zsh] {
                assert!(
                    host.metadata(&crate::action::managed_file_rollback_path(path))
                        .await
                        .is_ok()
                );
            }
            recover_pending_sys_operation(&rt).await;
            assert!(
                String::from_utf8(host.read(&bash).await.unwrap())
                    .unwrap()
                    .contains("later personal line")
            );
        }
        assert!(host.metadata(&journal).await.is_err());
    }
}

#[tokio::test]
async fn f18_sys_profile_save_during_completion_keeps_both_backups() {
    let (rt, bash, zsh, original) = interrupted_profile_switch().await;
    let host = rt.host();
    let journal = rt
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    // The retry already has a durable restoring-profile marker.
    let plan = rt.plan_sys_operation_recovery().await.unwrap();
    host.fail_write_after(&zsh, 0);
    rt.recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap_err();
    let retry = rt.plan_sys_operation_recovery().await.unwrap();
    host.save_after_write(&journal, &bash, b"# saved during completion\n");
    rt.recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&retry).unwrap())
        .await
        .unwrap_err();
    assert!(host.metadata(&journal).await.is_ok());
    for path in [&bash, &zsh] {
        assert!(
            host.metadata(&crate::action::managed_file_rollback_path(path))
                .await
                .is_ok()
        );
    }
    assert!(!rt.plan_sys_operation_recovery().await.unwrap().is_ready());
    host.put_file(&bash, original);
    recover_pending_sys_operation(&rt).await;
}

#[tokio::test]
async fn f18_sys_profile_preserves_later_save_and_mode() {
    let (rt, _, zsh, _) = interrupted_profile_switch().await;
    let host = rt.host();
    host.set_mode(&zsh, 0o100600).await.unwrap();
    let plan = rt.plan_sys_operation_recovery().await.unwrap();
    host.save_after_write(&zsh, &zsh, b"later save");
    let result = rt
        .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await;
    assert_eq!(host.metadata(&zsh).await.unwrap().unix_mode, Some(0o100644));
    assert_eq!(host.read(&zsh).await.unwrap(), b"later save");
    assert!(result.is_err());
    assert!(
        host.metadata(&crate::action::managed_file_rollback_path(&zsh))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn f18_sys_partial_profile_keeps_each_reviewed_decision() {
    let (runtime, bash, zsh, original) = interrupted_profile_switch().await;
    let host = runtime.host();
    let root = runtime.context().shine_dir.clone();
    let edited = host.read(&bash).await.unwrap_or_default();
    let plan = runtime.plan_sys_operation_recovery().await.unwrap();
    host.fail_write_after(&zsh, 0);
    assert!(
        runtime
            .recover_sys_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    assert_eq!(host.read(&bash).await.unwrap(), original);
    let retry = runtime.plan_sys_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&retry).unwrap();
    crate::runtime::tests::assert_save_after_locked_review_stops_recovery(
        host,
        &bash,
        &edited,
        &root.join(crate::runtime::SYS_OPERATION_JOURNAL_FILE),
        runtime.recover_sys_operation_approved(&approval),
    )
    .await;
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(host.read(&bash).await.unwrap(), original);
}

#[tokio::test]
async fn f18_sys_file_permissions_follow_recovery_direction() {
    {
        let op = LifecycleOperation::Uninstall;
        let (runtime, dest, _) = installed_managed_file_without_preset();
        let request = managed_request(op, "test", Some("managed"));
        let plan = runtime.plan_managed_sys(request.clone()).await.unwrap();
        interrupt_sys_manifest_write(&runtime, request, &plan).await;
        let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
        assert_eq!(recovery.steps[0].resource.as_deref(), Some("managed-file"));
        let permission = |access| PermissionV1::Filesystem {
            access,
            path: crate::runtime::review_path::review_path(runtime.context(), &dest),
        };
        assert!(
            !recovery
                .permissions
                .required
                .contains(&permission(FilesystemAccessV1::Remove))
        );
        assert!(
            recovery
                .permissions
                .required
                .contains(&permission(FilesystemAccessV1::Write))
        );
        recover_pending_sys_operation(&runtime).await;
        assert!(runtime.host().metadata(&dest).await.is_ok());
    }
}

#[tokio::test]
async fn f18_sys_recovery_reports_cleanup_only_when_rollback_material_remains() {
    let (runtime, dest, _) = installed_managed_file_without_preset();
    let rollback = crate::action::managed_file_rollback_path(&dest);
    runtime.host().fail_remove_after(&rollback, 0);
    assert!(
        run_reviewed_sys_file(&runtime, LifecycleOperation::Uninstall)
            .await
            .is_err()
    );
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");
    let cleanup = runtime.plan_sys_operation_recovery().await.unwrap();
    assert_eq!(
        cleanup.steps[0].resource.as_deref(),
        Some("managed-file-rollback")
    );
    let permission = |path: &Path, access| PermissionV1::Filesystem {
        access,
        path: crate::runtime::review_path::review_path(runtime.context(), path),
    };
    assert!(
        cleanup
            .permissions
            .required
            .contains(&permission(&rollback, FilesystemAccessV1::Remove))
    );
    for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
        assert!(
            !cleanup
                .permissions
                .required
                .contains(&permission(&dest, access))
        );
    }
    assert!(!cleanup.permissions.required.contains(&permission(
        &runtime.context().shine_dir.join("sys-manifest.toml"),
        FilesystemAccessV1::Write
    )));
    let report = recover_pending_sys_operation(&runtime).await;
    assert!(report.rolled_back_actions.is_empty());
    assert_eq!(report.summary.committed_cleanup, 1);
    assert_eq!(report.summary.rolled_back, 0);
    assert!(runtime.host().metadata(&dest).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_err());
}

#[tokio::test]
async fn committed_sys_file_recovery_verifies_final_resource_after_cleanup() {
    let (runtime, dest, backup) = legacy_with_backup().await;
    let rollback = crate::action::managed_file_rollback_path(&dest);
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
    runtime.host().fail_remove_after(&journal, 0);
    assert!(
        run_reviewed_sys_file(&runtime, LifecycleOperation::Uninstall)
            .await
            .is_err()
    );
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(
        runtime
            .inspect_sys_run_manifest()
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    assert_eq!(runtime.host().read(&dest).await.unwrap(), b"original");
    // An exact pre-action file layout is also invalid beyond the commit marker.
    runtime.host().put_file(&dest, b"desired".to_vec());
    runtime.host().put_file(&backup, b"original".to_vec());
    assert!(
        !runtime
            .plan_sys_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    runtime.host().remove_file(&backup).await.unwrap();
    runtime.host().put_file(&dest, b"original".to_vec());
    let report = recover_pending_sys_operation(&runtime).await;
    assert_eq!(report.summary, crate::runtime::RecoverySummary::default());
    assert_eq!(runtime.host().read(&dest).await.unwrap(), b"original");
    assert!(runtime.host().read(&journal).await.is_err());
    assert!(
        runtime
            .inspect_sys_run_manifest()
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

#[tokio::test]
async fn same_second_profile_switch_keeps_receipt_and_recovers_at_commit_boundary() {
    for os in ["arch", "ubuntu"] {
        for failure in [
            "none",
            "receipt",
            "staged-removal",
            "partial-rollback",
            "rollback-cleanup",
            "rollback-marker",
            "commit-marker",
            "cleanup",
            "receipt-conflict",
            "owned-conflict",
            "committed-owned-conflict",
            "lost-rollback",
            "invalid-journal",
        ] {
            let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
                .file(
                    format!("sys/{os}/shine.toml"),
                    br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
detect = { kind = 'path', path = '$HOME/.tool-present' }
install = { kind = 'package', provider = 'homebrew', package = 'tool' }
[[items.shell]]
shells = ['bash', 'zsh']
phase = 'post'
path = '$HOME/.tool/bin'
"#
                    .to_vec(),
                )
                .file(
                    format!("sys/{os}/profile/base.pre.sh"),
                    b"export BASE=1\n".to_vec(),
                )
                .build();
            let mut runtime = runtime(snapshot);
            runtime.context_mut_for_test().shell = crate::runtime::ShellType::Bash;
            runtime.host().put_file(
                runtime.context().home_dir.join(".tool-present"),
                b"present".to_vec(),
            );
            let request = SysProfilePlanRequest {
                os_id: os.into(),
                item_id: "tool".into(),
                enabled: true,
            };
            let first = runtime.plan_sys_profile(request.clone()).await.unwrap();
            runtime
                .set_sys_profile_approved(
                    request.clone(),
                    &PlanApprovalV1::for_reviewed_plan(&first).unwrap(),
                )
                .await
                .unwrap();
            let receipt = SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap();
            let bashrc = runtime.context().home_dir.join(".bashrc");
            let zshrc = runtime.context().home_dir.join(".zshrc");
            runtime
                .host()
                .put_file(&zshrc, b"# personal zsh\n".to_vec());
            runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
            let mut original_bash = runtime.host().read(&bashrc).await.unwrap();
            original_bash.extend_from_slice(b"\n\nalias mine=true\r\n");
            runtime
                .host()
                .put_file_with_mode(&bashrc, original_bash.clone(), 0o100640);
            let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
            let journal = runtime
                .context()
                .shine_dir
                .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE);
            match failure {
                "staged-removal" => runtime.host().fail_write_after(&bashrc, 0),
                "partial-rollback" | "rollback-marker" | "rollback-cleanup" | "receipt"
                | "receipt-conflict" | "owned-conflict" | "lost-rollback" | "invalid-journal" => {
                    runtime
                        .host()
                        .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 0)
                }
                "commit-marker" => runtime.host().fail_write_after(&journal, 2),
                "cleanup" | "committed-owned-conflict" => {
                    runtime.host().fail_remove_after(&journal, 0)
                }
                _ => {}
            }
            let result = runtime
                .set_sys_profile_approved(
                    request,
                    &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
                )
                .await;
            if failure == "none" {
                result.unwrap();
            } else {
                assert!(result.is_err(), "{os}/{failure}: expected injected failure");
                assert!(
                    runtime.host().read(&journal).await.is_ok(),
                    "{os}/{failure}: no recoverable journal"
                );
                let content =
                    String::from_utf8(runtime.host().read(&zshrc).await.unwrap()).unwrap();
                runtime.host().put_file(
                    &zshrc,
                    format!("{content}\n# later user edit\n").into_bytes(),
                );

                match failure {
                    "receipt-conflict" => {
                        let mut changed = receipt.clone();
                        changed.entries[0].profile_enabled = false;
                        changed
                            .save(runtime.host(), &runtime.context().shine_dir)
                            .await
                            .unwrap();
                    }
                    "owned-conflict" | "committed-owned-conflict" => {
                        runtime
                            .host()
                            .put_file(&zshrc, content.replace("source ", "exec ").into_bytes());
                    }
                    "lost-rollback" => {
                        runtime
                            .host()
                            .remove_file(&crate::action::managed_file_rollback_path(&bashrc))
                            .await
                            .unwrap();
                    }
                    "invalid-journal" => {
                        let bytes = runtime.host().read(&journal).await.unwrap();
                        let text = String::from_utf8(bytes).unwrap();
                        assert_eq!(text.matches("managed = false").count(), 2);
                        runtime.host().put_file(
                            &journal,
                            text.replace("managed = false", "managed = true")
                                .into_bytes(),
                        );
                        assert!(runtime.plan_sys_operation_recovery().await.is_err());
                        continue;
                    }
                    _ => {}
                }
                let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
                if matches!(
                    failure,
                    "receipt-conflict"
                        | "owned-conflict"
                        | "committed-owned-conflict"
                        | "lost-rollback"
                ) {
                    assert!(!recovery.is_ready(), "{os}/{failure} must fail closed");
                    assert!(PlanApprovalV1::for_reviewed_plan(&recovery).is_err());
                    continue;
                }
                assert!(recovery.is_ready(), "{os}/{failure}: {recovery:#?}");
                if failure == "staged-removal" {
                    assert!(runtime.host().read(&bashrc).await.is_err());
                    for target in [".bashrc", ".bashrc.shine.rollback"] {
                        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
                            .file(
                                "app/demo/shine.toml",
                                format!("dest='~/'\n[[files]]\nsource='data'\ntarget='{target}'\n")
                                    .into_bytes(),
                            )
                            .file("app/demo/data", b"app".to_vec())
                            .build();
                        let app = CoreRuntime::new(
                            runtime.host().clone(),
                            runtime.context().clone(),
                            snapshot,
                        );
                        let plan = app
                            .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
                            .await
                            .unwrap();
                        assert_plan_diagnostic(&plan, "app_sys_file_ownership_conflict");
                        assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
                    }
                }
                let recovery = if matches!(
                    failure,
                    "rollback-cleanup" | "rollback-marker" | "partial-rollback"
                ) {
                    if failure == "partial-rollback" {
                        // Reverse order restores Bash before the Zsh write fails.
                        runtime.host().fail_write_after(&zshrc, 0);
                    } else if failure == "rollback-marker" {
                        runtime.host().fail_write_after(&journal, 1);
                    } else {
                        // One backup is cleaned before the second removal fails.
                        runtime.host().fail_remove_after(
                            crate::action::managed_file_rollback_path(&bashrc),
                            0,
                        );
                    }
                    assert!(
                        runtime
                            .recover_sys_operation_approved(
                                &PlanApprovalV1::for_reviewed_plan(&recovery).unwrap()
                            )
                            .await
                            .is_err()
                    );
                    let mut bytes = runtime.host().read(&zshrc).await.unwrap();
                    bytes.extend_from_slice(b"# after rollback\n");
                    runtime.host().put_file_with_mode(&zshrc, bytes, 0o100600);
                    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::Sys, true)
                        .await;
                    let retry = runtime.plan_sys_operation_recovery().await.unwrap();
                    assert!(retry.is_ready());
                    retry
                } else {
                    recovery
                };
                let report = runtime
                    .recover_sys_operation_approved(
                        &PlanApprovalV1::for_reviewed_plan(&recovery).unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    report.review_profile_scripts,
                    failure != "cleanup",
                    "{os}/{failure}"
                );
                if matches!(
                    failure,
                    "rollback-cleanup" | "rollback-marker" | "partial-rollback"
                ) {
                    assert!(report.summary.restored_cleanup);
                    assert_eq!(report.summary.committed_cleanup, 0);
                    assert_eq!(
                        report.summary.rolled_back,
                        usize::from(failure == "partial-rollback")
                    );
                    assert_eq!(report.rolled_back_actions.len(), 1);
                }
            }
            assert!(runtime.host().read(&journal).await.is_err());
            assert_eq!(
                SysRunManifest::load(runtime.host(), &runtime.context().shine_dir)
                    .await
                    .unwrap(),
                receipt
            );
            let bash =
                String::from_utf8(runtime.host().read(&bashrc).await.unwrap_or_default()).unwrap();
            let zsh = String::from_utf8(runtime.host().read(&zshrc).await.unwrap()).unwrap();
            let committed = matches!(failure, "none" | "cleanup");
            assert_eq!(
                zsh.contains(&format!("shine {os} sys pre")),
                committed,
                "{os}/{failure}"
            );
            assert_eq!(
                bash.contains(&format!("shine {os} sys pre")),
                !committed,
                "{os}/{failure}"
            );
            if failure == "staged-removal" {
                assert_eq!(bash.as_bytes(), original_bash);
                assert_eq!(
                    runtime.host().metadata(&bashrc).await.unwrap().unix_mode,
                    Some(0o100640)
                );
            }
            if matches!(
                failure,
                "rollback-cleanup" | "rollback-marker" | "partial-rollback"
            ) {
                assert!(zsh.contains("# after rollback"));
                assert_eq!(
                    runtime.host().metadata(&zshrc).await.unwrap().unix_mode,
                    Some(0o100600)
                );
                assert!(
                    runtime
                        .host()
                        .metadata(&crate::action::managed_file_rollback_path(&bashrc))
                        .await
                        .is_err()
                );
            }
            assert!(zsh.contains("# personal zsh"));
            if failure != "none" {
                assert!(zsh.contains("# later user edit"));
            }
        }
    }
}

// Both items are detected, permission-free PATH integrations: B must be bound
// even though it adds neither an external-code boundary nor a permission.
fn profile_binding_fixture(b_enabled: bool) -> CoreRuntime<InMemoryHost> {
    let mut source = String::from("version = 2\n");
    for id in ["a", "b"] {
        source.push_str(&format!(
            r#"
[[items]]
id = '{id}'
label = '{id}'
detect = {{ kind = 'path', path = '$HOME/.present' }}
install = {{ kind = 'package', provider = 'apt', package = '{id}' }}
[items.permissions]
schema_version = 1
[[items.shell]]
shells = ['bash']
phase = 'post'
path = '$HOME/{id}/bin'
"#
        ));
    }
    let runtime = runtime(
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("sys/ubuntu/shine.toml", source.into_bytes())
            .build(),
    );
    runtime
        .host()
        .put_file(runtime.context().home_dir.join(".present"), vec![]);
    let manifest = SysRunManifest {
        schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
        entries: ["a", "b"]
            .into_iter()
            .map(|id| SysRunEntry {
                os_id: "ubuntu".into(),
                item_id: id.into(),
                label: id.into(),
                status: crate::runtime::SysItemStatus::Installed,
                detail: String::new(),
                updated_at: "1".into(),
                managed: false,
                profile_enabled: id == "a" || b_enabled,
                receipt: None,
            })
            .collect(),
    };
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        toml::to_string(&manifest).unwrap().into_bytes(),
    );
    runtime
}

async fn profile_binding_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    operation: PlanOperationV1,
    _force: bool,
) -> PlanV1 {
    match operation {
        PlanOperationV1::SysInit => runtime
            .plan_sys_init(SysInitPlanRequest {
                attached_only: false,
                migrate: false,
                os_id: "ubuntu".into(),
            })
            .await
            .unwrap(),
        PlanOperationV1::SysBootstrap => runtime
            .plan_sys_bootstrap(SysBootstrapPlanRequest {
                os_id: "ubuntu".into(),
                item_ids: vec!["a".into()],
                sys_shell: "bash".into(),
                input_versions: PlanningInputVersions::default(),
            })
            .await
            .unwrap(),
        _ => runtime
            .plan_sys_profile(SysProfilePlanRequest {
                os_id: "ubuntu".into(),
                item_id: "a".into(),
                enabled: operation == PlanOperationV1::SysProfileEnable,
            })
            .await
            .unwrap(),
    }
}

async fn profile_binding_apply(
    runtime: &CoreRuntime<InMemoryHost>,
    operation: PlanOperationV1,
    approval: &PlanApprovalV1,
) -> Result<()> {
    match operation {
        PlanOperationV1::SysInit => {
            runtime
                .init_sys_profile_approved(
                    SysInitPlanRequest {
                        attached_only: false,
                        migrate: false,
                        os_id: "ubuntu".into(),
                    },
                    approval,
                )
                .await?;
        }
        PlanOperationV1::SysBootstrap => {
            runtime
                .run_sys_bootstrap_approved(
                    SysBootstrapPlanRequest {
                        os_id: "ubuntu".into(),
                        item_ids: vec!["a".into()],
                        sys_shell: "bash".into(),
                        input_versions: PlanningInputVersions::default(),
                    },
                    approval,
                    &mut Interaction,
                    &mut crate::runtime::NullObserver,
                )
                .await?;
        }
        _ => {
            runtime
                .set_sys_profile_approved(
                    SysProfilePlanRequest {
                        os_id: "ubuntu".into(),
                        item_id: "a".into(),
                        enabled: operation == PlanOperationV1::SysProfileEnable,
                    },
                    approval,
                )
                .await?;
        }
    }
    Ok(())
}

async fn attach_for_disable(rt: &CoreRuntime<InMemoryHost>, op: PlanOperationV1) {
    if op == PlanOperationV1::SysProfileDisable {
        let plan = profile_binding_plan(rt, PlanOperationV1::SysInit, false).await;
        profile_binding_apply(
            rt,
            PlanOperationV1::SysInit,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn sys_profile_approval_binds_unselected_path_integrations() {
    for operation in [
        PlanOperationV1::SysProfileEnable,
        PlanOperationV1::SysProfileDisable,
        PlanOperationV1::SysBootstrap,
        PlanOperationV1::SysInit,
    ] {
        for before in [false, true] {
            let runtime = profile_binding_fixture(before);
            attach_for_disable(&runtime, operation).await;
            let plan = profile_binding_plan(&runtime, operation, false).await;
            assert!(plan.is_ready());
            let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
            // Independently execute both reviewed states, proving B changes output
            // and that detection/permissions do not prevent normal execution.
            for enabled in [false, true] {
                let control = profile_binding_fixture(enabled);
                attach_for_disable(&control, operation).await;
                let current = profile_binding_plan(&control, operation, false).await;
                profile_binding_apply(
                    &control,
                    operation,
                    &PlanApprovalV1::for_reviewed_plan(&current).unwrap(),
                )
                .await
                .unwrap();
                let output = control
                    .host()
                    .read(
                        &control
                            .context()
                            .home_dir
                            .join(".shine/profile/ubuntu-sys.post.sh"),
                    )
                    .await
                    .unwrap_or_default();
                assert_eq!(
                    String::from_utf8(output).unwrap().contains("/b/bin"),
                    enabled,
                    "{operation:?}"
                );
            }
            let path = runtime.context().shine_dir.join("sys-manifest.toml");
            let mut manifest: SysRunManifest = toml::from_str(
                &String::from_utf8(runtime.host().read(&path).await.unwrap()).unwrap(),
            )
            .unwrap();
            manifest
                .entries
                .iter_mut()
                .find(|entry| entry.item_id == "b")
                .unwrap()
                .profile_enabled = !before;
            let changed = toml::to_string(&manifest).unwrap().into_bytes();
            runtime.host().put_file(&path, changed.clone());
            let fresh = profile_binding_plan(&runtime, operation, false).await;
            assert!(fresh.is_ready());
            if operation != PlanOperationV1::SysProfileDisable {
                assert_eq!(plan.permissions, fresh.permissions);
            }
            assert_eq!(plan.code_boundaries, fresh.code_boundaries);
            let since = runtime.host().operations().len();
            let result = profile_binding_apply(&runtime, operation, &approval).await;
            assert_ne!(plan.fingerprint().unwrap(), fresh.fingerprint().unwrap());
            assert!(
                matches!(
                    result
                        .unwrap_err()
                        .downcast_ref::<crate::plan::PlanApprovalError>(),
                    Some(
                        crate::plan::PlanApprovalError::PlanChanged
                            | crate::plan::PlanApprovalError::PermissionSetChanged
                    )
                ),
                "{operation:?}: {before}"
            );
            assert!(
                runtime.host().operations()[since..]
                    .iter()
                    .all(|op| matches!(
                        op,
                        HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
                    ))
            );
            assert_eq!(runtime.host().read(&path).await.unwrap(), changed);
        }
    }
}

#[tokio::test]
async fn sys_profile_does_not_request_backup_or_conflict_permissions() {
    let runtime = profile_binding_fixture(true);
    for op in [
        PlanOperationV1::SysInit,
        PlanOperationV1::SysBootstrap,
        PlanOperationV1::SysProfileEnable,
    ] {
        let plan = profile_binding_plan(&runtime, op, false).await;
        assert!(plan.is_ready());
        assert!(!plan.permissions.required.iter().any(|p|matches!(p,PermissionV1::Filesystem{path,..} if path=="shine:profile" || path.contains(".base.")||path.contains(".merge.")||path.contains(".new."))));
    }
}

#[tokio::test]
async fn sys_profile_rechecks_app_startup_claim_before_any_profile_write() {
    for (operation, rollback) in [
        (PlanOperationV1::SysProfileEnable, false),
        (PlanOperationV1::SysProfileEnable, true),
        (PlanOperationV1::SysBootstrap, false),
        (PlanOperationV1::SysInit, false),
    ] {
        let mut runtime = profile_binding_fixture(false);
        runtime.context_mut_for_test().shell = crate::runtime::ShellType::Bash;
        let path = runtime.context().home_dir.join(".bashrc");
        runtime.host().put_file(&path, b"# personal\n".to_vec());
        let plan = profile_binding_plan(&runtime, operation, false).await;
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let (app_path, _) = seed_static_copy_app(&runtime, b"managed", None).await;
        let mut app = app_manifest(&runtime).await;
        assert_eq!(app.entries[0].destination, app_path);
        app.entries[0].destination = if rollback {
            crate::action::managed_file_rollback_path(&path)
        } else {
            path.clone()
        };
        app.save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let since = runtime.host().operations().len();
        let blocked = profile_binding_plan(&runtime, operation, false).await;
        assert_plan_diagnostic(&blocked, "app_sys_file_ownership_conflict");
        let err = profile_binding_apply(&runtime, operation, &approval)
            .await
            .unwrap_err();
        assert!(err.is::<crate::plan::PlanApprovalError>());
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|op| matches!(
                    op,
                    HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
                ))
        );
        assert_eq!(runtime.host().read(&path).await.unwrap(), b"# personal\n");
    }
}

#[tokio::test]
async fn interrupted_app_creation_blocks_sys_profile_before_app_receipt_exists() {
    let (runtime, request) = profile_toggle_fixture();
    let snap = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"dest='~/'\n[permissions]\nschema_version=1\n[[files]]\nsource='rc'\ntarget='.bashrc'\n".to_vec())
        .file("app/demo/rc", b"# app startup\n".to_vec()).build();
    let app = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snap);
    let install = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = app.plan_apps(install.clone()).await.unwrap();
    app.host()
        .fail_write_after(app.context().shine_dir.join("app-manifest.toml"), 0);
    assert!(
        app.install_apps_approved(
            install,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut crate::runtime::NullObserver,
            &mut Interaction
        )
        .await
        .is_err()
    );
    assert!(app_manifest(&app).await.entries.is_empty());
    assert!(app.app_operation_journal_bytes().await.unwrap().is_some());
    let blocked = runtime.plan_sys_profile(request).await.unwrap();
    assert_plan_diagnostic(&blocked, "app_sys_file_ownership_conflict");
    let recovery = app.plan_app_operation_recovery().await.unwrap();
    app.recover_app_operation_approved(&PlanApprovalV1::for_reviewed_plan(&recovery).unwrap())
        .await
        .unwrap();
    assert!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".bashrc"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn disabling_unrecorded_sys_profile_is_a_receipt_free_noop() {
    let (runtime, mut request) = profile_toggle_fixture();
    request.enabled = false;
    let since = runtime.host().operations().len();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    assert!(plan.steps.iter().all(|s| s.action == PlanActionV1::None));
    let report = runtime
        .set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    assert_eq!(
        report.outcome.unwrap().status,
        crate::runtime::SysItemStatus::Skipped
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

#[tokio::test]
async fn sys_profile_reorders_unchanged_phases_and_recovers_their_prior_order() {
    let (runtime, request) = profile_toggle_fixture();
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            runtime
                .presets()
                .get("sys/ubuntu/shine.toml")
                .unwrap()
                .to_vec(),
        )
        .file(
            "sys/ubuntu/profile/base.pre.sh",
            b"export BASE=1\n".to_vec(),
        )
        .build();
    let runtime = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snapshot);
    let profile = runtime.context().home_dir.join(".bashrc");
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let ordered = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
    let post = ordered.find("# >>> shine ubuntu sys post >>>").unwrap();
    let reversed = format!(
        "{}\n# personal\n{}\n",
        &ordered[post..],
        ordered[..post].trim_end()
    );
    for fail in [false, true] {
        runtime
            .host()
            .put_file(&profile, reversed.as_bytes().to_vec());
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        if fail {
            runtime
                .host()
                .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 0);
        }
        let result = runtime
            .set_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await;
        let updated = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
        assert!(
            updated.starts_with("# >>> shine ubuntu sys pre >>>"),
            "{updated}"
        );
        if fail {
            assert!(result.is_err());
            let edited = updated.replace("# personal", "# personal\n# later edit");
            runtime.host().put_file(&profile, edited.into_bytes());
            recover_pending_sys_operation(&runtime).await;
            let restored = String::from_utf8(runtime.host().read(&profile).await.unwrap()).unwrap();
            assert!(
                restored.starts_with("# >>> shine ubuntu sys post >>>"),
                "{restored}"
            );
            assert!(restored.contains("# later edit"));
            assert!(
                restored
                    .trim_end()
                    .ends_with("# <<< shine ubuntu sys pre <<<")
            );
        } else {
            result.unwrap();
        }
    }
}

#[tokio::test]
async fn mirror_blocks_sys_profile_even_without_foreign_receipts() {
    let (runtime, request) = profile_toggle_fixture();
    let approved = PlanApprovalV1::for_reviewed_plan(
        &runtime.plan_sys_profile(request.clone()).await.unwrap(),
    )
    .unwrap();
    let mirror = runtime.context().shine_dir.join("overlay");
    runtime.host().create_dir_all(&mirror).await.unwrap();
    runtime
        .host()
        .symlink(&mirror, &runtime.context().home_dir.join(".shine/profile"))
        .await
        .unwrap();
    let start = runtime.host().operations().len();
    assert!(
        !runtime
            .plan_sys_profile(request.clone())
            .await
            .is_ok_and(|p| p.is_ready())
    );
    assert!(
        runtime
            .set_sys_profile_approved(request, &approved)
            .await
            .is_err()
    );
    assert!(
        runtime.host().operations()[start..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
}

#[tokio::test]
async fn composed_sys_profile_checks_app_claims_even_with_current_startup_blocks() {
    let (runtime, mut request) = profile_toggle_fixture();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    request.enabled = false;
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    seed_static_copy_app(&runtime, b"managed", None).await;
    let mut app = app_manifest(&runtime).await;
    let dir = runtime.context().home_dir.join(".shine/profile");
    // The current pre phase remains untouched when disabling a post-only integration.
    app.entries[0].destination = dir.join("ubuntu-sys.pre.sh");
    app.save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(
        runtime
            .plan_sys_profile(request.clone())
            .await
            .unwrap()
            .is_ready()
    );
    for name in ["ubuntu-sys.post.sh"] {
        let path = dir.join(name);
        app.entries[0].destination = path.clone();
        app.save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let since = runtime.host().operations().len();
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        assert_plan_diagnostic(&plan, "app_sys_file_ownership_conflict");
        assert!(
            runtime
                .set_sys_profile_approved(request.clone(), &approval)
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

#[tokio::test]
async fn occupied_sys_profile_rollback_blocks_before_phase_publication() {
    let (runtime, mut request) = profile_toggle_fixture();
    let setup = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&setup).unwrap(),
        )
        .await
        .unwrap();
    request.enabled = false;
    let path = runtime.context().home_dir.join(".bashrc");
    let startup = String::from_utf8(runtime.host().read(&path).await.unwrap()).unwrap();
    let post = startup.find("# >>> shine ubuntu sys post >>>").unwrap();
    runtime
        .host()
        .put_file(path, startup.as_bytes()[post..].to_vec());
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let startup = runtime.context().home_dir.join(".bashrc");
    let rollback = crate::action::managed_file_rollback_path(&startup);
    runtime
        .host()
        .put_file(&rollback, b"personal backup".to_vec());
    let since = runtime.host().operations().len();
    let blocked = runtime.plan_sys_profile(request.clone()).await.unwrap();
    assert_plan_diagnostic(&blocked, "sys_profile_rollback_occupied");
    assert!(
        runtime
            .set_sys_profile_approved(request, &approval)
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

#[tokio::test]
async fn sys_profile_preserves_paths_claimed_by_managed_sys_receipts() {
    let (runtime, request) = profile_toggle_fixture();
    let artifact = runtime
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.post.sh");

    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let (_, _, mut owner) = installed_managed_file_without_preset();
    let mut manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    let rollback =
        crate::action::managed_file_rollback_path(&runtime.context().home_dir.join(".bashrc"));
    let other_target = runtime.context().home_dir.join("other-managed-file");
    for (target, backup) in [
        (&artifact, None),
        (&rollback, None),
        (&other_target, Some(artifact.clone())),
    ] {
        let Some(SystemReceipt::ManagedFile(file)) = &mut owner.receipt else {
            unreachable!()
        };
        file.destination = target.clone();
        file.backup = backup;
        manifest.entries = vec![owner.clone()];
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let since = runtime.host().operations().len();
        let blocked = runtime.plan_sys_profile(request.clone()).await.unwrap();
        assert_plan_diagnostic(&blocked, "sys_file_ownership_conflict");
        assert!(
            runtime
                .set_sys_profile_approved(request.clone(), &approval)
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

#[tokio::test]
async fn directory_at_sys_profile_cleanup_path_stops_before_publication() {
    let (runtime, request) = profile_toggle_fixture();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let path = runtime
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.post.sh");
    runtime.host().create_dir_all(&path).await.unwrap();
    let since = runtime.host().operations().len();
    let error = runtime.plan_sys_profile(request.clone()).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("ubuntu-sys.post.sh"),
        "{error:#}"
    );
    assert!(
        runtime
            .set_sys_profile_approved(request, &approval)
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

pub(super) async fn record_sys_file_owner(runtime: &CoreRuntime<InMemoryHost>, path: &Path) {
    let (_, _, mut owner) = installed_managed_file_without_preset();
    let Some(SystemReceipt::ManagedFile(file)) = &mut owner.receipt else {
        unreachable!()
    };
    file.destination = path.to_owned();
    let mut manifest = runtime.inspect_sys_run_manifest().await.unwrap();
    manifest.entries.push(owner);
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
}

#[tokio::test]
async fn sys_receipt_protects_shell_profile_on_completion_install_and_uninstall() {
    let runtime = runtime(shell_launcher_snapshot());
    let profile = crate::runtime::managed_shell_profile_path(
        &runtime.context().shine_dir,
        runtime.context().shell,
    );
    runtime.host().put_file(&profile, b"managed".to_vec());
    record_sys_file_owner(&runtime, &profile).await;
    let since = runtime.host().operations().len();
    let mut remove = shell_uninstall_request();
    remove.target = None;
    for request in [shell_install_request(), remove] {
        assert_plan_diagnostic(
            &runtime.plan_shells(request).await.unwrap(),
            "sys_shell_profile_ownership_conflict",
        );
    }
    assert!(runtime.install_shell_completion(false).await.is_err());
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ))
    );
    assert_eq!(runtime.host().read(&profile).await.unwrap(), b"managed");
}

#[tokio::test]
async fn pending_shell_profile_reserves_files_for_app_and_sys_until_recovery() {
    let runtime = runtime(shell_launcher_snapshot());
    runtime.install_shell_completion(false).await.unwrap();
    let mut remove = shell_uninstall_request();
    remove.target = None;
    let plan = runtime.plan_shells(remove.clone()).await.unwrap();
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
    assert!(
        runtime
            .uninstall_shells_approved(remove, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );

    let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
    let sys = String::from("version=2\n");
    for (name, path) in [
        ("hit", ".zshrc"),
        ("rollback", ".zshrc.shine.rollback"),
        ("free", "unrelated"),
    ] {
        builder = builder.file(format!("app/{name}/shine.toml"), format!("dest='~/'\n[permissions]\nschema_version=1\n[[files]]\nsource='data'\ntarget='{path}'\n").into_bytes())
            .file(format!("app/{name}/data"), b"data".to_vec());
    }
    let other = CoreRuntime::new(
        runtime.host().clone(),
        runtime.context().clone(),
        builder
            .file("sys/macos/shine.toml", sys.into_bytes())
            .file("sys/macos/profile/base.pre.sh", b"export BASE=1".to_vec())
            .file("sys/macos/data", b"data".to_vec())
            .build(),
    );
    for (name, path) in [
        ("hit", ".zshrc"),
        ("rollback", ".zshrc.shine.rollback"),
        ("free", "unrelated"),
    ] {
        let app = other
            .plan_apps(app_request(LifecycleOperation::Install, Some(name)))
            .await
            .unwrap();
        record_sys_file_owner(&other, &other.context().home_dir.join(path)).await;
        let sys = other
            .plan_managed_sys(managed_request(
                LifecycleOperation::Uninstall,
                "test",
                Some("managed"),
            ))
            .await
            .unwrap();
        other
            .host()
            .remove_file(&other.context().shine_dir.join("sys-manifest.toml"))
            .await
            .unwrap();
        assert_eq!(app.is_ready(), name == "free", "{name}: {app:?}");
        assert_eq!(sys.is_ready(), name == "free", "{name}: {sys:?}");
        if name != "free" {
            assert_plan_diagnostic(&app, "shell_profile_recovery_required");
            assert_plan_diagnostic(&sys, "shell_profile_recovery_required");
        }
    }
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let mut context = other.context().clone();
    context.platform = RuntimePlatform::Macos;
    context.shell = crate::runtime::ShellType::Zsh;
    let mac = CoreRuntime::new(other.host().clone(), context, other.presets().clone());
    assert!(!mac.plan_sys_init(init.clone()).await.unwrap().is_ready());
    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    runtime
        .recover_shell_operation_approved(&PlanApprovalV1::for_reviewed_plan(&recovery).unwrap())
        .await
        .unwrap();
    assert!(mac.plan_sys_init(init).await.unwrap().is_ready());
}

#[tokio::test]
async fn bootstrap_rejects_linked_startup_file_before_install_or_admin() {
    let (runtime, _) = profile_toggle_fixture();
    let request = SysBootstrapPlanRequest {
        os_id: "ubuntu".into(),
        item_ids: vec!["tool".into()],
        sys_shell: "bash".into(),
        input_versions: Default::default(),
    };
    let plan = runtime.plan_sys_bootstrap(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let path = runtime.context().home_dir.join(".bashrc");
    runtime
        .host()
        .symlink(&runtime.context().home_dir.join("personal"), &path)
        .await
        .unwrap();
    let since = runtime.host().operations().len();
    assert!(runtime.plan_sys_bootstrap(request.clone()).await.is_err());
    assert!(
        runtime
            .run_sys_bootstrap_approved(
                request,
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver
            )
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

#[tokio::test]
async fn position_only_profile_change_restores_original_layout_after_interruption() {
    let (runtime, request) = profile_toggle_fixture();
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            runtime
                .presets()
                .get("sys/ubuntu/shine.toml")
                .unwrap()
                .to_vec(),
        )
        .file(
            "sys/ubuntu/profile/base.pre.sh",
            b"export BASE=1\n".to_vec(),
        )
        .build();
    let runtime = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snapshot);
    let path = runtime.context().home_dir.join(".bashrc");
    let review = async || {
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_sys_profile(request.clone()).await.unwrap())
            .unwrap()
    };
    runtime
        .set_sys_profile_approved(request.clone(), &review().await)
        .await
        .unwrap();
    let current = String::from_utf8(runtime.host().read(&path).await.unwrap())
        .unwrap()
        .replace('\n', "\r\n");
    let misplaced = format!("\u{feff}# first\r\n{current}# last\r\n");
    runtime
        .host()
        .put_file(&path, misplaced.as_bytes().to_vec());
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        runtime
            .set_sys_profile_approved(request.clone(), &review().await)
            .await
            .is_err()
    );
    let moved = String::from_utf8(runtime.host().read(&path).await.unwrap()).unwrap();
    assert!(
        moved.starts_with("\u{feff}# >>> shine ubuntu sys pre >>>"),
        "{moved:?}"
    );
    assert!(
        moved
            .trim_end()
            .ends_with("# <<< shine ubuntu sys post <<<")
    );
    assert!(moved.contains("# first\r\n") && moved.contains("# last\r\n"));
    let edited = moved.replace("# first\r\n", "# first\r\n# later edit\r\n");
    runtime.host().put_file(&path, edited.as_bytes().to_vec());
    let recovery = runtime.plan_sys_operation_recovery().await.unwrap();
    assert!(!recovery.is_ready());
    assert_eq!(runtime.host().read(&path).await.unwrap(), edited.as_bytes());
    assert_eq!(
        runtime
            .host()
            .read(&crate::action::managed_file_rollback_path(&path))
            .await
            .unwrap(),
        misplaced.as_bytes()
    );
    runtime.host().put_file(&path, moved.into_bytes());
    recover_pending_sys_operation(&runtime).await;
    assert_eq!(
        runtime.host().read(&path).await.unwrap(),
        misplaced.as_bytes()
    );
}

#[tokio::test]
async fn profile_enable_reports_receipt_only_change_and_preserves_noop_timestamp() {
    let (mut runtime, request) = profile_toggle_fixture();
    let first = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&first).unwrap(),
        )
        .await
        .unwrap();
    // Keep the generated integration but simulate a lost enablement record.
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        b"schema_version = 1\nentries = []\n".to_vec(),
    );
    let apply = async |runtime: &CoreRuntime<InMemoryHost>| {
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        runtime
            .set_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap()
            .outcome
            .unwrap()
            .status
    };
    assert_eq!(
        apply(&runtime).await,
        crate::runtime::SysItemStatus::Updated
    );
    let path = runtime.context().shine_dir.join("sys-manifest.toml");
    let before = runtime.host().read(&path).await.unwrap();
    runtime.context_mut_for_test().captured_unix_time += 1;
    let noop = runtime.plan_sys_profile(request.clone()).await.unwrap();
    assert!(
        noop.steps
            .iter()
            .all(|step| step.action == PlanActionV1::None)
    );
    assert!(!noop.permissions.required.iter().any(|p| matches!(
        p,
        PermissionV1::Filesystem {
            access: FilesystemAccessV1::Write | FilesystemAccessV1::Remove,
            ..
        }
    )));
    let since = runtime.host().operations().len();
    assert_eq!(
        apply(&runtime).await,
        crate::runtime::SysItemStatus::Skipped
    );
    assert_eq!(runtime.host().read(&path).await.unwrap(), before);
    assert!(!runtime.host().operations()[since..].contains(&HostOperation::Write(path)));
}

#[tokio::test]
async fn disabling_revoked_integration_checks_only_remaining_profile_code() {
    let (runtime, mut request) = profile_toggle_fixture();
    let metadata = String::from_utf8_lossy(runtime.presets().get("sys/ubuntu/shine.toml").unwrap())
        .replace("path = '$HOME/.tool/bin'", "fragment = 'profile/tool.sh'");
    let mut context = runtime.context().clone();
    context.is_external_presets = true;
    let snapshot = |with_base| {
        let mut builder = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(&context.presets_dir)
            .file("sys/ubuntu/shine.toml", metadata.as_bytes().to_vec())
            .file("sys/ubuntu/profile/tool.sh", b"echo ok # revoked".to_vec());
        if with_base {
            builder = builder.file(
                "sys/ubuntu/profile/base.pre.sh",
                b"export EXTERNAL_BASE=1".to_vec(),
            );
        }
        builder.build()
    };
    let mut installed = CoreRuntime::new(runtime.host().clone(), context.clone(), snapshot(false));
    let requirements = installed
        .external_code_requirements_for_os("sys/tool", "ubuntu")
        .await
        .unwrap()
        .requirements;
    installed.context_mut_for_test().trust_grants = requirements
        .iter()
        .map(crate::trust::TrustGrantV1::for_reviewed_requirement)
        .collect();
    let plan = installed.plan_sys_profile(request.clone()).await.unwrap();
    installed
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let profile = context.home_dir.join(".shine/profile/ubuntu-sys.post.sh");
    assert!(
        String::from_utf8(installed.host().read(&profile).await.unwrap())
            .unwrap()
            .contains("# revoked")
    );
    request.enabled = false;
    // Both fresh runtimes share the installed files and receipt, with no grant.
    for with_base in [true, false] {
        let next = CoreRuntime::new(runtime.host().clone(), context.clone(), snapshot(with_base));
        let plan = next.plan_sys_profile(request.clone()).await.unwrap();
        assert!(
            !plan
                .code_boundaries
                .iter()
                .any(|b| b.target == "sys/tool" && b.entry_kind == CodeEntryKindV2::SysProfileCode)
        );
        if with_base {
            assert_plan_diagnostic(&plan, "sys_external_code_not_allowed");
            assert!(
                plan.code_boundaries
                    .iter()
                    .any(|b| b.target == "sys/profile/ubuntu")
            );
        } else {
            let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
            next.set_sys_profile_approved(request.clone(), &approval)
                .await
                .unwrap();
            let manifest = next.inspect_sys_run_manifest().await.unwrap();
            assert!(!manifest.entries[0].profile_enabled);
            assert!(
                next.host()
                    .read(&context.home_dir.join(".shine/profile/ubuntu-sys.post.sh"))
                    .await
                    .is_err()
            );
        }
    }
}

#[tokio::test]
async fn switching_shells_keeps_empty_and_whitespace_only_startup_files() {
    for remaining in ["", " \n\t\r\n"] {
        let (mut runtime, request) = profile_toggle_fixture();
        let path = runtime.context().home_dir.join(".bashrc");
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        runtime
            .set_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        let original = format!(
            "{}{remaining}",
            String::from_utf8(runtime.host().read(&path).await.unwrap()).unwrap()
        );
        runtime
            .host()
            .put_file_with_mode(&path, original.into_bytes(), 0o100600);
        runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        runtime
            .set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap();
        assert_eq!(
            runtime.host().read(&path).await.unwrap(),
            remaining.as_bytes()
        );
        assert_eq!(
            runtime.host().metadata(&path).await.unwrap().unix_mode,
            Some(0o100600)
        );
    }
}

#[tokio::test]
async fn disabling_last_phase_releases_owner_idempotently() {
    let (runtime, mut request) = profile_toggle_fixture();
    let apply = async |request: SysProfilePlanRequest| {
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        runtime
            .set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap()
            .outcome
            .unwrap()
    };
    apply(request.clone()).await;
    let dir = runtime.context().home_dir.join(".shine/profile");
    let active = dir.join("ubuntu-sys.post.sh");
    let base = dir.join("ubuntu-sys.post.base.sh");
    assert!(runtime.host().metadata(&base).await.is_err());
    request.enabled = false;
    for _ in 0..2 {
        apply(request.clone()).await;
        assert!(runtime.host().metadata(&active).await.is_err());
        assert!(
            runtime
                .host()
                .metadata(&runtime.sys_profile_owner_path("ubuntu"))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn configs_sharing_home_cannot_take_over_sys_profile() {
    let (first, request) = profile_toggle_fixture();
    let mut context = first.context().clone();
    context.shine_dir = context.home_dir.join("another-config");
    let other = CoreRuntime::new(first.host().clone(), context, first.presets().clone());
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "ubuntu".into(),
    };
    let old = first.plan_sys_init(init.clone()).await.unwrap();
    let plan = other.plan_sys_profile(request.clone()).await.unwrap();
    other
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let profile = first
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.post.sh");
    let before = first.host().read(&profile).await.unwrap();
    let receipt = other.inspect_sys_run_manifest().await.unwrap();
    assert_eq!(
        other
            .recorded_profile_owner_matches("ubuntu")
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        first
            .recorded_profile_owner_matches("ubuntu")
            .await
            .unwrap(),
        Some(false)
    );
    assert!(
        first
            .host()
            .operations()
            .contains(&HostOperation::AcquireOperationLock(
                first.context().home_dir.join(".shine/sys-profile.lock")
            ))
    );
    assert!(
        first
            .init_sys_profile_approved(
                init.clone(),
                &PlanApprovalV1::for_reviewed_plan(&old).unwrap()
            )
            .await
            .is_err()
    );
    let refresh = first.plan_sys_init(init.clone()).await.unwrap();
    assert_plan_diagnostic(&refresh, "sys_profile_configuration_conflict");
    assert_plan_diagnostic(
        &first.plan_sys_profile(request).await.unwrap(),
        "sys_profile_configuration_conflict",
    );
    assert_eq!(first.host().read(&profile).await.unwrap(), before);
    assert_eq!(other.inspect_sys_run_manifest().await.unwrap(), receipt);
}

#[tokio::test]
async fn app_cache_purge_preflights_nested_sys_files_before_removal() {
    let (runtime, _) = profile_toggle_fixture();
    let mut request = app_request(LifecycleOperation::Uninstall, None);
    request.purge = true;
    let file = runtime.context().presets_dir.join("app/demo/extra/config");
    runtime.host().put_file(&file, b"sys owned".to_vec());
    let previous = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(previous.is_ready());
    record_sys_file_owner(&runtime, &file).await;
    let protected = runtime.plan_apps(request.clone()).await.unwrap();
    assert_plan_diagnostic(&protected, "app_cache_retained_for_sys");
    assert!(protected.is_ready());
    assert!(
        runtime
            .uninstall_apps_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&previous).unwrap(),
                &mut crate::runtime::NullObserver,
                &mut Interaction
            )
            .await
            .is_err()
    );
    runtime
        .uninstall_apps_approved(
            request,
            &PlanApprovalV1::for_reviewed_plan(&protected).unwrap(),
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&file).await.unwrap(), b"sys owned");
}

#[tokio::test]
async fn removed_bootstrap_item_can_still_be_disabled_by_receipt() {
    let (runtime, mut request) = profile_toggle_fixture();
    let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
    runtime
        .set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            b"version = 2\nitems = []\n".to_vec(),
        )
        .build();
    for snapshot in [
        snapshot,
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    ] {
        request.enabled = true;
        let retired = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snapshot);
        assert!(retired.plan_sys_profile(request.clone()).await.is_err());
        request.enabled = false;
        let plan = retired.plan_sys_profile(request.clone()).await.unwrap();
        assert!(plan.is_ready() && plan.code_boundaries.iter().all(|b| b.target != "sys/tool"));
        retired
            .set_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        assert!(!retired.inspect_sys_run_manifest().await.unwrap().entries[0].profile_enabled);
        let active = retired
            .context()
            .home_dir
            .join(".shine/profile/ubuntu-sys.post.sh");
        assert!(retired.host().metadata(&active).await.is_err());
        request.enabled = true;
        let plan = runtime.plan_sys_profile(request.clone()).await.unwrap();
        runtime
            .set_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn composed_profile_plans_do_not_require_git() {
    let (runtime, _) = profile_toggle_fixture();
    let init = runtime
        .plan_sys_init(SysInitPlanRequest {
            attached_only: false,
            migrate: false,
            os_id: "ubuntu".into(),
        })
        .await
        .unwrap();
    let bootstrap = runtime
        .plan_sys_bootstrap(SysBootstrapPlanRequest {
            os_id: "ubuntu".into(),
            item_ids: vec!["tool".into()],
            sys_shell: "bash".into(),
            input_versions: Default::default(),
        })
        .await
        .unwrap();
    for plan in [init, bootstrap] {
        assert!(plan.is_ready());
        assert!(!plan.permissions.required.contains(&PermissionV1::Command {
            program: "git".into()
        }));
    }
}

#[tokio::test]
async fn legacy_profile_with_an_unrecognized_section_requires_ownership_review() {
    let (runtime, request) = profile_toggle_fixture();
    let active = runtime
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.post.sh");
    runtime
        .host()
        .put_file(&active, b"# shine sys/old\n# generated\n".to_vec());
    let plan = runtime.plan_sys_profile(request).await.unwrap();
    assert_plan_diagnostic(&plan, "sys_profile_owner_missing");
    assert_eq!(
        runtime.host().read(&active).await.unwrap(),
        b"# shine sys/old\n# generated\n"
    );
}

#[tokio::test]
async fn missing_catalog_cannot_silently_disable_another_enabled_integration() {
    let (runtime, mut request) = profile_toggle_fixture();
    let spec =
        std::str::from_utf8(runtime.presets().get("sys/ubuntu/shine.toml").unwrap()).unwrap();
    let other = spec
        .strip_prefix("version = 2\n")
        .unwrap()
        .replace("'tool'", "'other'");
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            format!("{spec}\n{other}").into_bytes(),
        )
        .build();
    let full = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snapshot);
    for name in ["other", "tool"] {
        request.item_id = name.into();
        let plan = full.plan_sys_profile(request.clone()).await.unwrap();
        full.set_sys_profile_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
        )
        .await
        .unwrap();
    }
    request.enabled = false;
    let plan = full.plan_sys_profile(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let missing = CoreRuntime::new(
        runtime.host().clone(),
        runtime.context().clone(),
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    );
    let since = runtime.host().operations().len();
    for incomplete in [&runtime, &missing] {
        let error = incomplete
            .plan_sys_profile(request.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("other"));
        assert!(
            incomplete
                .set_sys_profile_approved(request.clone(), &approval)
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
    full.set_sys_profile_approved(request, &approval)
        .await
        .unwrap();
    let bytes = runtime
        .host()
        .read(
            &runtime
                .context()
                .home_dir
                .join(".shine/profile/ubuntu-sys.post.sh"),
        )
        .await
        .unwrap();
    let active = String::from_utf8(bytes).unwrap();
    assert!(active.contains("# shine sys/other") && !active.contains("# shine sys/tool"));
}

fn account_file_runtime(target: &str) -> CoreRuntime<InMemoryHost> {
    let app = format!(
        "dest='~/'\n[permissions]\nschema_version=1\n[[files]]\nsource='data'\ntarget='{target}'\n"
    );
    runtime(
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/demo/shine.toml", app.into_bytes())
            .file("app/demo/data", b"data".to_vec())
            .build(),
    )
}

async fn account_file_plans(runtime: &CoreRuntime<InMemoryHost>) -> (PlanV1, PlanV1) {
    let app = runtime
        .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
        .await
        .unwrap();
    let meta = std::str::from_utf8(runtime.presets().get("app/demo/shine.toml").unwrap()).unwrap();
    let path = runtime.context().home_dir.join(
        meta.split("target='")
            .nth(1)
            .unwrap()
            .trim_end()
            .trim_end_matches('\''),
    );
    record_sys_file_owner(runtime, &path).await;
    let sys = runtime
        .plan_managed_sys(managed_request(
            LifecycleOperation::Uninstall,
            "test",
            Some("managed"),
        ))
        .await
        .unwrap();
    runtime
        .host()
        .remove_file(&runtime.context().shine_dir.join("sys-manifest.toml"))
        .await
        .unwrap();
    (app, sys)
}

#[tokio::test]
async fn f16_missing_profile_directory_blocks_app_and_managed_sys_files() {
    let runtime = account_file_runtime(".shine/profile");
    let (app, sys) = account_file_plans(&runtime).await;
    assert_eq!((app.is_ready(), sys.is_ready()), (false, false));
    let sibling = account_file_runtime(".shine/profile/custom.json");
    let (app, sys) = account_file_plans(&sibling).await;
    assert!(app.is_ready() && sys.is_ready());
}

#[tokio::test]
async fn f16_account_directories_and_control_descendants_follow_the_home_alias() {
    for target in [
        "account/profile",
        ".shine",
        "account/sys-profile.lock/child",
        "account/profile/ubuntu-sys.owner.json/child",
    ] {
        let mut runtime = account_file_runtime(target);
        let home = runtime.context().home_dir.clone();
        runtime.context_mut_for_test().shine_dir = home.join("custom");
        runtime
            .host()
            .create_dir_all(&home.join("account"))
            .await
            .unwrap();
        runtime
            .host()
            .symlink(&home.join("account"), &home.join(".shine"))
            .await
            .unwrap();
        let (app, sys) = account_file_plans(&runtime).await;
        assert_eq!((app.is_ready(), sys.is_ready()), (false, false), "{target}");
    }
}

#[tokio::test]
async fn f16_account_directory_rechecked_before_file_publication() {
    let mut runtime = account_file_runtime("account/profile");
    let home = runtime.context().home_dir.clone();
    runtime.context_mut_for_test().shine_dir = home.join("custom");
    let account = home.join("account");
    runtime.host().create_dir_all(&account).await.unwrap();
    let (app, sys) = account_file_plans(&runtime).await;
    assert!(app.is_ready() && sys.is_ready());
    runtime
        .host()
        .symlink(&account, &home.join(".shine"))
        .await
        .unwrap();
    let io = runtime.io();
    let profile = account.join("profile");
    assert!(io.write_atomic(&profile, b"bad").await.is_err());
    io.create_dir_all(&profile).await.unwrap();
    io.write_atomic(&profile.join("custom.json"), b"ok")
        .await
        .unwrap();
}

#[tokio::test]
async fn sys_owner_records_are_reserved_for_profile_writers() {
    for owner in ["ubuntu", "macos-login"] {
        let runtime = account_file_runtime(&format!(".shine/profile/{owner}-sys.owner.json"));
        let path = runtime.sys_profile_owner_path(owner);
        for exists in [false, true] {
            if exists {
                runtime.host().put_file(
                    &path,
                    serde_json::to_vec(&runtime.context().shine_dir).unwrap(),
                );
            }
            let (app, sys) = account_file_plans(&runtime).await;
            assert!(!app.is_ready() && !sys.is_ready());
            assert_plan_diagnostic(&app, "app_sys_file_ownership_conflict");
            assert_plan_diagnostic(&sys, "sys_file_ownership_conflict");
        }
    }
}

#[tokio::test]
async fn legacy_default_profile_recognizes_a_config_directory_alias() {
    let (mut runtime, request) = profile_toggle_fixture();
    let default = runtime.context().shine_dir.clone();
    runtime.host().put_file(
        default.join("profile/ubuntu-sys.pre.sh"),
        b"# personal\n".to_vec(),
    );
    runtime.host().put_file(
        runtime.sys_profile_owner_path("ubuntu"),
        serde_json::to_vec(&default).unwrap(),
    );
    let alias = runtime.context().home_dir.join("alias");
    runtime.host().symlink(&default, &alias).await.unwrap();
    runtime.context_mut_for_test().shine_dir = alias;
    assert!(
        runtime
            .plan_sys_profile(request.clone())
            .await
            .unwrap()
            .is_ready()
    );
    runtime.context_mut_for_test().shine_dir = runtime.context().home_dir.join("different");
    assert_plan_diagnostic(
        &runtime.plan_sys_profile(request).await.unwrap(),
        "sys_profile_configuration_conflict",
    );
}

#[tokio::test]
async fn plain_legacy_receipt_only_blocks_when_a_generated_section_exists() {
    let (runtime, _) = profile_toggle_fixture();
    let metadata =
        std::str::from_utf8(runtime.presets().get("sys/ubuntu/shine.toml").unwrap()).unwrap();
    let plain = metadata.split("[[items.shell]]").next().unwrap();
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("sys/ubuntu/shine.toml", plain.as_bytes().to_vec())
        .build();
    let runtime = CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), snapshot);
    runtime.host().put_file(runtime.context().shine_dir.join("sys-manifest.toml"), b"[[entries]]\nos_id='ubuntu'\nitem_id='tool'\nlabel='Tool'\nstatus='installed'\nupdated_at='1'\n".to_vec());
    let request = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "ubuntu".into(),
    };
    assert!(
        runtime
            .plan_sys_init(request.clone())
            .await
            .unwrap()
            .is_ready()
    );
    runtime.host().put_file(
        runtime
            .context()
            .home_dir
            .join(".shine/profile/ubuntu-sys.post.sh"),
        b"# shine sys/tool\n".to_vec(),
    );
    assert!(
        runtime
            .plan_sys_init(request)
            .await
            .unwrap_err()
            .to_string()
            .contains("tool")
    );
}

#[tokio::test]
async fn managed_sys_cannot_remove_through_reserved_alias() {
    for (dir, target, code) in [
        ("rendered/shell", "alias/new", "shell_output_reserved"),
        ("overlay", "alias/missing/new", "shine_state_reserved"),
        (
            ".shine-overlay-clone-test",
            "alias/new",
            "shine_state_reserved",
        ),
        ("", "alias/app-lifecycle.lock", "shine_state_reserved"),
        ("", "alias/config-write.lock", "shine_state_reserved"),
    ] {
        let runtime = runtime(static_copy_app_snapshot(b"managed"));
        let output = runtime.context().shine_dir.join(dir);
        runtime.host().create_dir_all(&output).await.unwrap();
        runtime
            .host()
            .symlink(&output, &runtime.context().home_dir.join(".config/alias"))
            .await
            .unwrap();
        {
            record_sys_file_owner(
                &runtime,
                &runtime.context().home_dir.join(".config").join(target),
            )
            .await;
            let operation = LifecycleOperation::Uninstall;
            let plan = runtime
                .plan_managed_sys(managed_request(operation, "test", Some("managed")))
                .await
                .unwrap();
            assert_plan_diagnostic(&plan, code);
            assert!(!plan.is_ready());
        }
    }
}

fn login_fixture() -> (CoreRuntime<InMemoryHost>, SysProfilePlanRequest) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/macos/shine.toml",
            br#"version = 2
[[items]]
id = "tool"
label = "Tool"
permissions = { schema_version = 1 }
detect = { kind = "path", path = "$HOME/.tool-present" }
install = { kind = "package", provider = "homebrew", package = "tool" }
[[items.shell]]
shells = ["zsh"]
phase = "login"
env = { LOGIN_TOOL = "yes" }
[[items.shell]]
shells = ["zsh"]
phase = "post"
env = { INTERACTIVE_TOOL = "yes" }
[[items]]
id = "plain"
label = "Plain"
detect = { kind = "path", path = "$HOME/.plain-present" }
install = { kind = "package", provider = "homebrew", package = "plain" }
"#
            .to_vec(),
        )
        .build();
    let mut rt = runtime(snapshot);
    rt.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    rt.context_mut_for_test().platform = RuntimePlatform::Macos;
    rt.host()
        .put_file(rt.context().home_dir.join(".tool-present"), vec![]);
    (
        rt,
        SysProfilePlanRequest {
            os_id: "macos".into(),
            item_id: "tool".into(),
            enabled: true,
        },
    )
}

#[tokio::test]
async fn sys_login_rejects_other_shells_and_platforms_before_composition() {
    let (rt, _) = login_fixture();
    let text = std::str::from_utf8(rt.presets().get("sys/macos/shine.toml").unwrap()).unwrap();
    for shells in [r#"["bash"]"#, r#"["zsh", "bash"]"#, r#"["powershell"]"#] {
        assert!(crate::runtime::parse_sys_manifest(&text.replace(r#"["zsh"]"#, shells)).is_err());
    }
    for os in ["ubuntu", "arch", "windows", "custom"] {
        let rt = runtime(
            PresetSnapshot::builder(PresetSourceKind::Embedded)
                .file(format!("sys/{os}/shine.toml"), text.as_bytes().to_vec())
                .build(),
        );
        let error = rt.load_sys_preset(os).await.unwrap_err();
        assert!(format!("{error:#}").contains("macOS Zsh"));
    }
}

#[tokio::test]
async fn sys_login_is_optional_and_disable_recovers_only_the_owned_loader() {
    let (rt, mut req) = login_fixture();
    let home = &rt.context().home_dir;
    let host = rt.host();
    let path = home.join(".zprofile");
    let script = home.join(".shine/profile/macos-sys.login.sh");
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let plan = rt.plan_sys_init(init.clone()).await.unwrap();
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: review_path(rt.context(), &path),
            })
    );
    rt.init_sys_profile_approved(
        init.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await
    .unwrap();
    assert!(host.metadata(&path).await.is_err() && host.metadata(&script).await.is_err());
    let personal = "\u{feff}export PERSONAL=1\r\n";
    host.put_file_with_mode(&path, personal.as_bytes().to_vec(), 0o100600);
    let plan = rt.plan_sys_profile(req.clone()).await.unwrap();
    assert_file_permissions(
        &rt,
        &plan,
        &[
            (FilesystemAccessV1::Write, &path),
            (FilesystemAccessV1::Write, &script),
        ],
    );
    rt.set_sys_profile_approved(
        req.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await
    .unwrap();
    let installed = String::from_utf8(host.read(&path).await.unwrap()).unwrap();
    assert!(
        installed.starts_with(personal)
            && installed.ends_with("# <<< shine macos sys login <<<\r\n")
    );
    assert!(!installed.contains("sys pre") && !installed.contains("sys post"));
    assert!(
        !String::from_utf8(host.read(&home.join(".zshrc")).await.unwrap())
            .unwrap()
            .contains("sys login")
    );
    let code = String::from_utf8(host.read(&script).await.unwrap()).unwrap();
    assert!(code.contains("LOGIN_TOOL") && !code.contains("INTERACTIVE_TOOL"));
    let plan = rt.plan_sys_init(init.clone()).await.unwrap();
    let outcome = rt
        .init_sys_profile_approved(init, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    assert_eq!(outcome.status, crate::runtime::SysItemStatus::Skipped);

    req.enabled = false;
    let plan = rt.plan_sys_profile(req.clone()).await.unwrap();
    host.fail_write_after(rt.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        rt.set_sys_profile_approved(
            req.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(host.read(&path).await.unwrap(), personal.as_bytes());
    let edited = format!("{personal}# later edit\n");
    host.put_file_with_mode(&path, edited.as_bytes().to_vec(), 0o100600);
    let report = recover_pending_sys_operation(&rt).await;
    assert!(report.review_profile_scripts);
    let restored = String::from_utf8(host.read(&path).await.unwrap()).unwrap();
    assert_eq!(restored, installed.replacen(personal, &edited, 1));
    let plan = rt.plan_sys_profile(req.clone()).await.unwrap();
    rt.set_sys_profile_approved(req, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    let disabled = String::from_utf8(host.read(&path).await.unwrap()).unwrap();
    assert_eq!(disabled, edited);
    assert_eq!(
        host.metadata(&path).await.unwrap().unix_mode,
        Some(0o100600)
    );
}

#[tokio::test]
async fn sys_login_binds_profile_inputs_and_does_not_attach_conflicting_code() {
    for name in [".zprofile", ".shine/profile/macos-sys.login.sh"] {
        let (rt, req) = login_fixture();
        let plan = rt.plan_sys_profile(req.clone()).await.unwrap();
        rt.host()
            .put_file(rt.context().home_dir.join(name), b"edited".to_vec());
        let err = rt
            .set_sys_profile_approved(req, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("blocked")
                || err.to_string().contains("Plan changed")
                || err.to_string().contains("permission set changed"),
            "{name}: {err:#}"
        );
        assert!(
            !rt.host()
                .operations()
                .iter()
                .any(|op| matches!(op, HostOperation::Write(_)))
        );
    }
    let (rt, req) = login_fixture();
    let home = &rt.context().home_dir;
    rt.host().put_file(
        home.join(".shine/profile/macos-sys.login.sh"),
        b"unrelated\n".to_vec(),
    );
    let plan = rt.plan_sys_profile(req.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "sys_profile_owner_missing");
    assert!(rt.host().metadata(&home.join(".zprofile")).await.is_err());
}

async fn enabled_login_fixture() -> (CoreRuntime<InMemoryHost>, SysProfilePlanRequest) {
    let (rt, request) = login_fixture();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&rt.plan_sys_profile(request.clone()).await.unwrap())
            .unwrap();
    rt.set_sys_profile_approved(request.clone(), &approval)
        .await
        .unwrap();
    (rt, request)
}

fn second_login_config(rt: &CoreRuntime<InMemoryHost>) -> CoreRuntime<InMemoryHost> {
    let mut context = rt.context().clone();
    context.shine_dir = context.home_dir.join("second-config");
    CoreRuntime::new(rt.host().clone(), context, rt.presets().clone())
}

fn assert_link_not_accessed(operations: &[HostOperation], path: &Path, target: &Path) {
    for op in operations {
        match op {
            HostOperation::AcquireOperationLock(_) => {}
            HostOperation::Read(p) if p != path && p != target => {}
            _ => panic!("unexpected operation while refusing linked profile: {op:?}"),
        }
    }
}

#[tokio::test]
async fn sys_login_disable_rejects_linked_loader_without_recording_success() {
    let (rt, mut request) = enabled_login_fixture().await;
    let host = rt.host();
    let home = &rt.context().home_dir;
    let path = home.join(".zprofile");
    let target = home.join("dotfiles/zprofile");
    let receipt = rt.context().shine_dir.join("sys-manifest.toml");
    let original = host.read(&path).await.unwrap();
    let enabled = host.read(&receipt).await.unwrap();
    request.enabled = false;
    let approval =
        PlanApprovalV1::for_reviewed_plan(&rt.plan_sys_profile(request.clone()).await.unwrap())
            .unwrap();
    host.rename(&path, &target).await.unwrap();
    host.symlink(&target, &path).await.unwrap();
    let since = host.operations().len();
    assert!(
        rt.set_sys_profile_approved(request.clone(), &approval)
            .await
            .is_err()
    );
    let error = rt.plan_sys_profile(request).await.unwrap_err();
    assert!(format!("{error:#}").contains(".zprofile"), "{error:#}");
    assert_link_not_accessed(&host.operations()[since..], &path, &target);
    assert_eq!(host.read_link(&path).await.unwrap(), target);
    assert_eq!(host.read(&target).await.unwrap(), original);
    assert_eq!(host.read(&receipt).await.unwrap(), enabled);
}

#[tokio::test]
async fn sys_login_init_checks_previous_owner_before_taking_over_a_linked_profile() {
    let (first, _) = enabled_login_fixture().await;
    let host = first.host();
    let home = &first.context().home_dir;
    let second = second_login_config(&first);
    let request = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let plan = second.plan_sys_init(request.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "sys_profile_configuration_conflict");
    let path = home.join(".zprofile");
    let target = home.join("dotfiles/zprofile");
    let original = host.read(&path).await.unwrap();
    let zshrc = host.read(&home.join(".zshrc")).await.ok();
    let owner = first.sys_profile_owner_path("macos");
    let previous = host.read(&owner).await.unwrap();
    host.rename(&path, &target).await.unwrap();
    host.symlink(&target, &path).await.unwrap();
    let since = host.operations().len();
    let error = second.plan_sys_init(request.clone()).await.unwrap_err();
    assert!(format!("{error:#}").contains(".zprofile"), "{error:#}");
    assert_link_not_accessed(&host.operations()[since..], &path, &target);
    assert_eq!(host.read(&owner).await.unwrap(), previous);
    assert_eq!(host.read(&home.join(".zshrc")).await.ok(), zshrc);
    assert_eq!(host.read_link(&path).await.unwrap(), target);
    assert_eq!(host.read(&target).await.unwrap(), original);

    // If the previous configuration disappears, its script can still run.
    host.remove_file(&first.context().shine_dir.join("sys-manifest.toml"))
        .await
        .unwrap();
    assert!(second.plan_sys_init(request.clone()).await.is_err());

    host.remove_file(&path).await.unwrap();
    host.rename(&target, &path).await.unwrap();
    assert!(!second.plan_sys_init(request).await.unwrap().is_ready());
    assert_eq!(host.read(&owner).await.unwrap(), previous);
}

#[tokio::test]
async fn sys_login_missing_receipts_cannot_clear_a_linked_loader() {
    let (first, _) = enabled_login_fixture().await;
    let host = first.host();
    let home = &first.context().home_dir;
    let second = second_login_config(&first);
    let path = home.join(".zprofile");
    let target = home.join("dotfiles/zprofile");
    host.rename(&path, &target).await.unwrap();
    host.symlink(&target, &path).await.unwrap();
    let receipt = first.context().shine_dir.join("sys-manifest.toml");
    let mut manifest = first.inspect_sys_run_manifest().await.unwrap();
    host.remove_file(&receipt).await.unwrap();
    let request = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let check = async |rt: &CoreRuntime<InMemoryHost>| {
        let since = host.operations().len();
        let error = rt.plan_sys_init(request.clone()).await.unwrap_err();
        assert!(format!("{error:#}").contains(".zprofile"), "{error:#}");
        assert_link_not_accessed(&host.operations()[since..], &path, &target);
    };
    // Last-copy uninstall preserves links. Reinstalling an unrelated tool
    // recreates the manifest without settling the old login integration.
    check(&first).await;
    manifest.entries[0].item_id = "plain".into();
    manifest.entries[0].profile_enabled = false;
    manifest
        .save(host, &first.context().shine_dir)
        .await
        .unwrap();
    check(&second).await;
    check(&first).await;
    // One disabled item does not establish detachment for a different retained section.
    host.put_file(
        home.join(".shine/profile/macos-sys.login.sh"),
        b"# shine sys/plain\n".to_vec(),
    );
    check(&second).await;
}

#[tokio::test]
async fn sys_login_account_owner_is_bound_to_approval_before_publication() {
    let (rt, toggle) = login_fixture();
    let path = rt.sys_profile_owner_path("macos");
    let plan = rt.plan_sys_profile(toggle.clone()).await.unwrap();
    assert_file_permissions(&rt, &plan, &[(FilesystemAccessV1::Write, &path)]);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let other = second_login_config(&rt);
    let foreign = serde_json::to_vec(&other.context().shine_dir).unwrap();
    rt.host().put_file(&path, foreign.clone());
    let error = rt
        .set_sys_profile_approved(toggle, &approval)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("blocked") || error.to_string().contains("Plan changed"),
        "{error:#}"
    );
    assert_eq!(rt.host().read(&path).await.unwrap(), foreign);
    assert!(
        rt.host()
            .metadata(&rt.context().home_dir.join(".zprofile"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sys_login_unrelated_link_is_untouched_without_active_login_items() {
    let (rt, mut toggle) = enabled_login_fixture().await;
    // A retained login script by itself does not prove that a loader is still active.
    toggle.enabled = false;
    let plan = rt.plan_sys_profile(toggle.clone()).await.unwrap();
    rt.set_sys_profile_approved(
        toggle.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await
    .unwrap();
    let home = &rt.context().home_dir;
    assert!(
        rt.host()
            .metadata(&home.join(".shine/profile/macos-sys.login.sh"))
            .await
            .is_err()
    );
    let path = home.join(".zprofile");
    let target = home.join("dotfiles/zprofile");
    rt.host().put_file(&target, b"personal\n".to_vec());
    rt.host().remove_file(&path).await.unwrap();
    rt.host().symlink(&target, &path).await.unwrap();
    let request = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let other = second_login_config(&rt);
    for config in [&rt, &other] {
        let plan = config.plan_sys_init(request.clone()).await.unwrap();
        assert!(plan.is_ready());
        config
            .init_sys_profile_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            config
                .recorded_profile_owner_matches("macos")
                .await
                .unwrap(),
            None
        );
    }
    assert_eq!(rt.host().read(&target).await.unwrap(), b"personal\n");
}

#[tokio::test]
async fn sys_login_enable_recovery_preserves_edited_personal_trailing_blank_lines() {
    let (rt, request) = login_fixture();
    let host = rt.host();
    let path = rt.context().home_dir.join(".zprofile");
    let personal = "export ORIGINAL=1\n\n";
    host.put_file(&path, personal.as_bytes().to_vec());
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    host.fail_write_after(rt.context().shine_dir.join("sys-manifest.toml"), 0);
    assert!(
        rt.set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .is_err()
    );
    let interrupted = String::from_utf8(host.read(&path).await.unwrap()).unwrap();
    assert!(interrupted.contains("sys login >>>"));
    host.put_file(
        &path,
        interrupted.replace("ORIGINAL", "EDITED").into_bytes(),
    );
    let report = recover_pending_sys_operation(&rt).await;
    assert!(report.review_profile_scripts);
    assert_eq!(host.read(&path).await.unwrap(), b"export EDITED=1\n\n");
}

struct PlainInstaller<'a> {
    runtime: &'a CoreRuntime<InMemoryHost>,
    restored_profile: Option<Vec<u8>>,
}

impl RuntimeObserver for PlainInstaller<'_> {
    fn emit(&mut self, event: crate::runtime::RuntimeEvent) {
        if let crate::runtime::RuntimeEvent::SysBootstrapItemStart { item_id, .. } = event
            && item_id == "plain"
        {
            let home = &self.runtime.context().home_dir;
            let host = self.runtime.host();
            host.put_file(home.join(".plain-present"), vec![]);
            if let Some(bytes) = self.restored_profile.take() {
                host.put_file(home.join(".zprofile"), bytes);
            }
        }
    }
}

fn login_bootstrap_fixture() -> (CoreRuntime<InMemoryHost>, SysBootstrapPlanRequest) {
    let (rt, _) = login_fixture();
    rt.host()
        .put_file_with_mode("/opt/homebrew/bin/brew", vec![], 0o100755);
    rt.host()
        .queue_process_output(Ok(crate::runtime::ProcessOutput {
            exit_code: Some(0),
            ..Default::default()
        }));
    (
        rt,
        SysBootstrapPlanRequest {
            os_id: "macos".into(),
            sys_shell: "zsh".into(),
            item_ids: vec!["plain".into()],
            ..bootstrap_request()
        },
    )
}

async fn disabled_login_bootstrap() -> (CoreRuntime<InMemoryHost>, SysBootstrapPlanRequest) {
    let (rt, mut toggle) = enabled_login_fixture().await;
    toggle.enabled = false;
    let plan = rt.plan_sys_profile(toggle.clone()).await.unwrap();
    rt.set_sys_profile_approved(toggle, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    let request = SysBootstrapPlanRequest {
        os_id: "macos".into(),
        sys_shell: "zsh".into(),
        item_ids: vec!["tool".into()],
        ..bootstrap_request()
    };
    (rt, request)
}

#[tokio::test]
async fn sys_login_bootstrap_receipt_failure_keeps_a_disabled_loader_detached() {
    let (rt, request) = disabled_login_bootstrap().await;
    let host = rt.host();
    let home = &rt.context().home_dir;
    let path = home.join(".zprofile");
    let manifest = rt.context().shine_dir.join("sys-manifest.toml");
    let before = host.read(&manifest).await.unwrap();
    assert!(host.read(&path).await.unwrap().is_empty());
    let plan = rt.plan_sys_bootstrap(request.clone()).await.unwrap();
    rt.host().fail_write_after(&manifest, 0);
    let since = host.operations().len();
    let error = rt
        .run_sys_bootstrap_approved(
            request,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("failed to write sys manifest"),
        "{error:#}"
    );
    assert_eq!(rt.host().read(&manifest).await.unwrap(), before);
    assert!(rt.host().read(&path).await.unwrap().is_empty());
    assert!(
        !host.operations()[since..]
            .iter()
            .any(|op| matches!(op, HostOperation::Write(p) if p != &manifest))
    );

    // Moving that file into dotfiles must not revive the disabled integration.
    let target = home.join("dotfiles/zprofile");
    host.rename(&path, &target).await.unwrap();
    host.symlink(&target, &path).await.unwrap();
    let second = second_login_config(&rt);
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let plan = second.plan_sys_init(init.clone()).await.unwrap();
    second
        .init_sys_profile_approved(init, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    assert!(host.read(&target).await.unwrap().is_empty());
    assert_eq!(host.read_link(&path).await.unwrap(), target);
}

#[tokio::test]
async fn sys_login_bootstrap_loader_failure_keeps_enabled_intent_for_init() {
    let (rt, request) = disabled_login_bootstrap().await;
    let host = rt.host();
    let home = &rt.context().home_dir;
    let path = home.join(".zprofile");
    let plan = rt.plan_sys_bootstrap(request.clone()).await.unwrap();
    host.fail_write_after(&path, 0);
    let error = rt
        .run_sys_bootstrap_approved(
            request,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("shine sys refresh"), "{error:#}");
    assert!(host.read(&path).await.unwrap().is_empty());
    assert!(rt.inspect_sys_run_manifest().await.unwrap().entries[0].profile_enabled);
    let manifest = rt.context().shine_dir.join("sys-manifest.toml");
    let saved = host.read(&manifest).await.unwrap();
    let init = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let plan = rt.plan_sys_init(init.clone()).await.unwrap();
    rt.init_sys_profile_approved(
        init.clone(),
        &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(host.read(&manifest).await.unwrap(), saved);
    assert!(
        String::from_utf8(host.read(&path).await.unwrap())
            .unwrap()
            .contains("sys login >>>")
    );
    let target = home.join("dotfiles/zprofile");
    host.rename(&path, &target).await.unwrap();
    host.symlink(&target, &path).await.unwrap();
    let error = second_login_config(&rt)
        .plan_sys_init(init)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains(".zprofile"), "{error:#}");
}

#[tokio::test]
async fn sys_login_bootstrap_cannot_detach_a_loader_restored_during_installation() {
    let (rt, request) = login_bootstrap_fixture();
    let home = &rt.context().home_dir;
    let path = home.join(".zprofile");
    let (source, _) = enabled_login_fixture().await;
    let restored = source.host().read(&path).await.unwrap();
    let plan = rt.plan_sys_bootstrap(request.clone()).await.unwrap();
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: review_path(rt.context(), &path),
            })
    );
    let mut observer = PlainInstaller {
        runtime: &rt,
        restored_profile: Some(restored.clone()),
    };
    let result = rt
        .run_sys_bootstrap_approved(
            request.clone(),
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut observer,
        )
        .await;
    assert!(observer.restored_profile.is_none());
    assert_eq!(rt.host().read(&path).await.unwrap(), restored);
    assert!(
        !rt.host()
            .operations()
            .contains(&HostOperation::Write(path.clone()))
    );
    result.unwrap();
    assert!(rt.host().metadata(&home.join(".zshrc")).await.is_err());
    assert_eq!(
        rt.inspect_sys_run_manifest().await.unwrap().entries.len(),
        1
    );
    assert!(
        rt.recorded_profile_owner_matches("macos")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn sys_login_bootstrap_composes_only_successful_integrations() {
    use crate::runtime::SysItemStatus;
    for fail_login in [false, true] {
        let (rt, mut request) = login_bootstrap_fixture();
        request.item_ids.push("tool".into());
        let home = &rt.context().home_dir;
        if fail_login {
            rt.host()
                .remove_file(&home.join(".tool-present"))
                .await
                .unwrap();
            rt.host()
                .queue_process_output(Ok(crate::runtime::ProcessOutput {
                    exit_code: Some(1),
                    ..Default::default()
                }));
        }
        let plan = rt.plan_sys_bootstrap(request.clone()).await.unwrap();
        let path = home.join(".zprofile");
        assert_file_permissions(&rt, &plan, &[(FilesystemAccessV1::Write, &path)]);
        let report = rt
            .run_sys_bootstrap_approved(
                request,
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
                &mut Interaction,
                &mut PlainInstaller {
                    runtime: &rt,
                    restored_profile: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(report.outcomes[0].status, SysItemStatus::Installed);
        assert_eq!(
            report.outcomes[1].status,
            if fail_login {
                SysItemStatus::Failed
            } else {
                SysItemStatus::AlreadyInstalled
            }
        );
        assert_eq!(
            rt.host().metadata(&home.join(".zshrc")).await.is_ok(),
            !fail_login
        );
        assert_eq!(rt.host().metadata(&path).await.is_ok(), !fail_login);
        assert_eq!(
            rt.host()
                .metadata(&home.join(".shine/profile/macos-sys.login.sh"))
                .await
                .is_ok(),
            !fail_login
        );
        let manifest = rt.inspect_sys_run_manifest().await.unwrap();
        assert!(manifest.entries.iter().any(|e| e.item_id == "plain"));
        assert_eq!(
            manifest
                .entries
                .iter()
                .any(|e| e.item_id == "tool" && e.profile_enabled),
            !fail_login
        );
    }
}

#[tokio::test]
async fn sys_attached_upgrade_never_reconnects_after_approval() {
    let (rt, request) = profile_toggle_fixture();
    let plan = rt.plan_sys_profile(request.clone()).await.unwrap();
    rt.set_sys_profile_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap();
    let req = SysInitPlanRequest {
        os_id: "ubuntu".into(),
        attached_only: true,
        migrate: false,
    };
    let path = rt
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.post.sh");
    rt.host().put_file(&path, b"changed".to_vec());
    let approved =
        PlanApprovalV1::for_reviewed_plan(&rt.plan_sys_init(req.clone()).await.unwrap()).unwrap();
    for path in [
        path,
        rt.sys_profile_owner_path("ubuntu"),
        rt.context().home_dir.join(".bashrc"),
        rt.context().home_dir.join(".zshrc"),
    ] {
        if rt.host().metadata(&path).await.is_ok() {
            rt.host().remove_file(&path).await.unwrap();
        }
    }
    assert!(!rt.attached_sys_profile("ubuntu").await.unwrap());
    assert!(rt.init_sys_profile_approved(req, &approved).await.is_err());
    assert_eq!(
        rt.recorded_profile_owner_matches("ubuntu").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn sys_removal_binds_original_and_managed_modes_across_admin_wait() {
    for change in ["backup", "backup mode", "target", "target mode", "none"] {
        let (rt, dest, backup) = legacy_with_backup().await;
        let host = rt.host().clone();
        host.put_file_with_mode(&dest, b"managed".to_vec(), 0o100644);
        host.put_file_with_mode(&backup, b"original".to_vec(), 0o100644);
        let mut manifest = rt.inspect_sys_run_manifest().await.unwrap();
        let Some(SystemReceipt::ManagedFile(file)) = &mut manifest.entries[0].receipt else {
            unreachable!()
        };
        file.privileged = true;
        manifest.save(&host, &rt.context().shine_dir).await.unwrap();
        let request = managed_request(LifecycleOperation::Uninstall, "test", None);
        let plan = rt.plan_managed_sys(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let (h, d, b) = (host.clone(), dest.clone(), backup.clone());
        let mut admin = AdminResponse {
            calls: 0,
            on_grant: Some(Box::new(move || match change {
                "backup" => h.put_file_with_mode(&b, b"changed".to_vec(), 0o100644),
                "backup mode" => h.put_file_with_mode(&b, b"original".to_vec(), 0o100600),
                "target" => h.put_file_with_mode(&d, b"edited".to_vec(), 0o100644),
                "target mode" => h.put_file_with_mode(&d, b"managed".to_vec(), 0o100600),
                _ => {}
            })),
        };
        let since = host.operations().len();
        let result = rt
            .run_managed_sys_approved(
                request,
                &approval,
                &mut admin,
                &mut crate::runtime::NullObserver,
            )
            .await;
        assert_eq!(admin.calls, 1);
        if change == "none" {
            assert_eq!(result.unwrap().summary.failed, 0);
            assert_eq!(host.read(&dest).await.unwrap(), b"original");
            assert!(
                rt.inspect_sys_run_manifest()
                    .await
                    .unwrap()
                    .entries
                    .is_empty()
            );
        } else {
            assert!(result.is_err(), "{change} was accepted");
            assert!(
                !host.operations()[since..]
                    .iter()
                    .any(|op| matches!(op, HostOperation::Write(_) | HostOperation::Remove(_)))
            );
            assert_eq!(
                host.read(&dest).await.unwrap(),
                if change == "target" {
                    &b"edited"[..]
                } else {
                    b"managed"
                }
            );
            assert_eq!(
                host.read(&backup).await.unwrap(),
                if change == "backup" {
                    &b"changed"[..]
                } else {
                    b"original"
                }
            );
            assert_eq!(rt.inspect_sys_run_manifest().await.unwrap(), manifest);
        }
    }
}

#[tokio::test]
async fn sys_removal_never_reads_through_a_link() {
    for exists in [true, false] {
        let (rt, dest, _) = installed_managed_file_without_preset();
        let host = rt.host();
        let original = dest.with_file_name("mine");
        host.remove_file(&dest).await.unwrap();
        if exists {
            host.put_file(&original, b"managed".to_vec());
        }
        host.symlink(&original, &dest).await.unwrap();
        let since = host.operations().len();
        let plan = rt
            .plan_managed_sys(managed_request(LifecycleOperation::Uninstall, "test", None))
            .await;
        assert!(
            !host.operations()[since..]
                .iter()
                .any(|op| matches!(op,HostOperation::Read(p) if p==&dest || p==&original))
        );
        assert!(!plan.is_ok_and(|p| p.is_ready()));
    }
}

#[tokio::test]
async fn sys_unrecorded_backup_is_outside_removal_approval() {
    for missing in [false, true] {
        let (rt, dest, _) = installed_managed_file_without_preset();
        let host = rt.host();
        if missing {
            host.remove_file(&dest).await.unwrap();
        }
        let backup = crate::install::backup_path(&dest);
        host.put_file(&backup, b"private".to_vec());
        let since = host.operations().len();
        let request = managed_request(LifecycleOperation::Uninstall, "test", Some("managed"));
        let plan = rt.plan_managed_sys(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let path = crate::runtime::review_path::review_path(rt.context(), &backup);
        assert!(
            !plan
                .permissions
                .required
                .iter()
                .any(|p| matches!(p, PermissionV1::Filesystem {path: p, ..} if p == &path))
        );
        host.remove_file(&backup).await.unwrap();
        let other = dest.with_file_name("personal");
        host.put_file(&other, b"other".to_vec());
        host.symlink(&other, &backup).await.unwrap();
        let result = rt
            .run_managed_sys_approved(
                request,
                &approval,
                &mut Interaction,
                &mut crate::runtime::NullObserver,
            )
            .await
            .unwrap();
        assert_eq!(result.summary.failed, 0);
        assert!(
            !host.operations()[since..]
                .iter()
                .any(|op| matches!(op, HostOperation::Read(p) if p==&backup || p==&other))
        );
        assert_eq!(
            host.metadata(&backup).await.unwrap().kind,
            crate::runtime::FileKind::Symlink
        );
        assert_eq!(host.read(&other).await.unwrap(), b"other");
        assert!(
            rt.inspect_sys_run_manifest()
                .await
                .unwrap()
                .entries
                .is_empty()
        );
    }
}

#[tokio::test]
async fn sys_removal_rejects_only_the_ambiguous_os_and_item() {
    let (rt, dest, entry) = installed_managed_file_without_preset();
    rt.host().remove_file(&dest).await.unwrap();
    let software = SysRunEntry {
        managed: false,
        profile_enabled: true,
        receipt: None,
        ..entry.clone()
    };
    let mut manifest = SysRunManifest {
        entries: vec![entry, software.clone()],
        ..Default::default()
    };
    for _ in 0..2 {
        manifest
            .save(rt.host(), &rt.context().shine_dir)
            .await
            .unwrap();
        for target in [Some("managed"), None] {
            let request = managed_request(LifecycleOperation::Uninstall, "test", target);
            assert!(rt.plan_managed_sys(request).await.is_err());
        }
        manifest.entries.reverse();
    }
    manifest.entries[1].os_id = "another".into();
    manifest.entries.extend(vec![
        SysRunEntry {
            item_id: "unrelated".into(),
            ..software
        };
        2
    ]);
    manifest
        .save(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    run_reviewed_sys_file(&rt, LifecycleOperation::Uninstall)
        .await
        .unwrap();
    assert_eq!(
        rt.inspect_sys_run_manifest().await.unwrap().entries,
        manifest.entries[1..]
    );
}
