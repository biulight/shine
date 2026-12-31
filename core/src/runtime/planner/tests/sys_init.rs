use super::*;

fn request() -> SysInitPlanRequest {
    SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "ubuntu".into(),
    }
}
fn snapshot(kind: PresetSourceKind, pre: Option<&str>, post: Option<&str>) -> PresetSnapshot {
    let mut builder =
        PresetSnapshot::builder(kind).file("sys/ubuntu/shine.toml", b"version = 2\n".to_vec());
    for (phase, content) in [("pre", pre), ("post", post)] {
        if let Some(content) = content {
            builder = builder.file(
                format!("sys/ubuntu/profile/base.{phase}.sh"),
                content.as_bytes().to_vec(),
            );
        }
    }
    builder.build()
}
fn enabled_tool_manifest(os_id: &str, detail: &str) -> Vec<u8> {
    toml::to_string(&SysRunManifest {
        schema_version: crate::runtime::SYS_MANIFEST_SCHEMA_VERSION,
        entries: vec![SysRunEntry {
            os_id: os_id.into(),
            item_id: "tool".into(),
            label: "Tool".into(),
            status: crate::runtime::SysItemStatus::Installed,
            detail: detail.into(),
            updated_at: "1".into(),
            managed: false,
            profile_enabled: true,
            receipt: None,
        }],
    })
    .unwrap()
    .into_bytes()
}

async fn approve_init(runtime: &CoreRuntime<InMemoryHost>) -> PlanApprovalV1 {
    let plan = runtime.plan_sys_init(request()).await.unwrap();
    PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
}

async fn apply(runtime: &CoreRuntime<InMemoryHost>) -> crate::runtime::SysItemOutcome {
    let approval = approve_init(runtime).await;
    runtime
        .init_sys_profile_approved(request(), &approval)
        .await
        .unwrap()
}

#[tokio::test]
async fn sys_init_no_items_preserves_code_and_is_idempotent_without_receipts_or_execution() {
    let runtime = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("export PRE=1\nhello() { echo hi; }\n"),
        Some("set -o vi\n"),
    ));
    let plan = runtime.plan_sys_init(request()).await.unwrap();
    assert_eq!(plan.operation, PlanOperationV1::SysInit);
    assert!(plan.is_ready());
    assert!(
        runtime
            .host()
            .operations()
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Updated
    );
    let active = runtime
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.pre.sh");
    assert!(
        runtime
            .host()
            .read(&active)
            .await
            .unwrap()
            .ends_with(b"export PRE=1\nhello() { echo hi; }\n")
    );
    let since = runtime.host().operations().len();
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Skipped
    );
    assert!(
        !runtime.host().operations()[since..]
            .iter()
            .any(|op| matches!(op, HostOperation::Write(_)))
    );
    assert!(!runtime.host().operations().iter().any(|op| matches!(
        op,
        HostOperation::Run { .. } | HostOperation::AuthorizeAdmin { .. }
    )));
    assert!(
        runtime
            .host()
            .metadata(&runtime.context().shine_dir.join("sys-manifest.toml"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sys_init_external_base_requires_its_own_scoped_grant_even_without_items() {
    let mut runtime = runtime(snapshot(
        PresetSourceKind::External,
        Some("export PRE=1\n"),
        None,
    ));
    assert!(!runtime.plan_sys_init(request()).await.unwrap().is_ready());
    let requirements = runtime
        .external_code_requirements("sys/profile/ubuntu")
        .await
        .unwrap()
        .requirements;
    assert_eq!(requirements.len(), 1);
    assert_eq!(
        requirements[0].capability,
        TrustCapabilityV1::SysProfileCode
    );
    let mut wrong = crate::trust::TrustGrantV1::for_reviewed_requirement(&requirements[0]);
    wrong.target = "sys/tool".into();
    runtime.context_mut_for_test().trust_grants = vec![wrong];
    assert!(!runtime.plan_sys_init(request()).await.unwrap().is_ready());
    runtime.context_mut_for_test().trust_grants =
        vec![crate::trust::TrustGrantV1::for_reviewed_requirement(
            &requirements[0],
        )];
    assert!(runtime.plan_sys_init(request()).await.unwrap().is_ready());
    apply(&runtime).await;
}

#[tokio::test]
async fn sys_refresh_ignores_comment_only_external_templates() {
    let rt = runtime(snapshot(
        PresetSourceKind::External,
        Some("  # pre\r\n"),
        Some("\u{feff}# post\n "),
    ));
    let plan = rt.plan_sys_init(request()).await.unwrap();
    assert!(plan.is_ready() && plan.permissions.required.is_empty());
    assert!(
        plan.steps
            .iter()
            .all(|step| step.action == PlanActionV1::None)
    );
}

#[tokio::test]
async fn sys_init_missing_base_is_empty_and_needs_no_external_base_grant() {
    let runtime = runtime(snapshot(PresetSourceKind::External, None, None));
    assert!(
        runtime
            .external_code_requirements("sys/profile/ubuntu")
            .await
            .unwrap()
            .requirements
            .is_empty()
    );
    assert!(runtime.plan_sys_init(request()).await.unwrap().is_ready());
    apply(&runtime).await;
    for file in [
        ".bashrc",
        ".shine/profile/ubuntu-sys.pre.sh",
        ".shine/profile/ubuntu-sys.owner.json",
    ] {
        assert!(
            runtime
                .host()
                .metadata(&runtime.context().home_dir.join(file))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn sys_init_rejects_changes_to_every_profile_input_and_manifest_before_writes() {
    for relative in [
        ".bashrc",
        ".zshrc",
        ".shine/profile/ubuntu-sys.pre.sh",
        ".shine/sys-manifest.toml",
    ] {
        let runtime = runtime(snapshot(
            PresetSourceKind::Embedded,
            Some("export PRE=1\n"),
            None,
        ));
        let approval = approve_init(&runtime).await;
        runtime.host().put_file(
            runtime.context().home_dir.join(relative),
            b"changed".to_vec(),
        );
        let since = runtime.host().operations().len();
        assert!(
            runtime
                .init_sys_profile_approved(request(), &approval)
                .await
                .is_err(),
            "{relative}"
        );
        assert!(
            !runtime.host().operations()[since..]
                .iter()
                .any(|op| matches!(op, HostOperation::Write(_) | HostOperation::Run { .. })),
            "{relative}"
        );
    }
}

#[tokio::test]
async fn sys_init_rejects_unsupported_shell_and_corrupt_recovery() {
    let mut runtime = runtime(snapshot(PresetSourceKind::Embedded, None, None));
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Fish;
    assert!(runtime.plan_sys_init(request()).await.is_err());
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Bash;
    runtime.host().put_file(
        runtime
            .context()
            .shine_dir
            .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE),
        b"pending".to_vec(),
    );
    assert!(runtime.plan_sys_init(request()).await.is_err());
}

#[tokio::test]
async fn refresh_changes_only_generated_files_and_ignores_legacy_material() {
    let rt = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("echo ok\n"),
        Some("# description only\n"),
    ));
    apply(&rt).await;
    let dir = rt.context().home_dir.join(".shine/profile");
    let path = dir.join("ubuntu-sys.pre.sh");
    let current = rt.host().read(&path).await.unwrap();
    let crlf = String::from_utf8(current.clone())
        .unwrap()
        .replace('\n', "\r\n");
    rt.host()
        .put_file_with_mode(&path, crlf.as_bytes().to_vec(), 0o100600);
    assert_eq!(
        apply(&rt).await.status,
        crate::runtime::SysItemStatus::Skipped
    );
    assert_eq!(rt.host().read(&path).await.unwrap(), crlf.as_bytes());
    for suffix in ["base", "new", "merge"] {
        let material = dir.join(format!("ubuntu-sys.pre.{suffix}.sh"));
        rt.host().put_file(&material, b"retained".to_vec());
        rt.host()
            .put_file_with_mode(&path, b"edited".to_vec(), 0o100600);
        apply(&rt).await;
        assert_eq!(rt.host().read(&path).await.unwrap(), current);
        assert_eq!(rt.host().read(&material).await.unwrap(), b"retained");
        assert_eq!(
            rt.host().metadata(&path).await.unwrap().unix_mode,
            Some(0o100600)
        );
    }
    assert!(
        rt.host()
            .metadata(&dir.join("ubuntu-sys.post.sh"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sys_init_preserves_enabled_items_and_requires_each_external_integration() {
    let preset = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
detect = { kind = 'command', command = 'never-detect-me' }
install = { kind = 'package', provider = 'apt', package = 'never-install-me' }
[[items.shell]]
shells = ['bash', 'zsh']
phase = 'post'
fragment = 'profile/tool.sh'
"#
            .to_vec(),
        )
        .file(
            "sys/ubuntu/profile/base.post.sh",
            b"export BASE=1\n".to_vec(),
        )
        .overlay_file("sys/ubuntu/profile/tool.sh", b"export TOOL=1\n".to_vec())
        .build();
    let mut runtime = runtime(preset);
    let manifest = enabled_tool_manifest("ubuntu", "original");
    let manifest_path = runtime.context().shine_dir.join("sys-manifest.toml");
    runtime.host().put_file(&manifest_path, manifest.clone());
    assert!(
        runtime
            .external_code_requirements("sys/profile/ubuntu")
            .await
            .unwrap()
            .requirements
            .is_empty()
    );
    assert!(!runtime.plan_sys_init(request()).await.unwrap().is_ready());
    let requirements = runtime
        .external_code_requirements("sys/tool")
        .await
        .unwrap()
        .requirements;
    runtime.context_mut_for_test().trust_grants = requirements
        .iter()
        .map(crate::trust::TrustGrantV1::for_reviewed_requirement)
        .collect();
    apply(&runtime).await;
    assert_eq!(runtime.host().read(&manifest_path).await.unwrap(), manifest);
    let post = runtime
        .host()
        .read(
            &runtime
                .context()
                .home_dir
                .join(".shine/profile/ubuntu-sys.post.sh"),
        )
        .await
        .unwrap();
    let post = String::from_utf8(post).unwrap();
    assert!(post.find("BASE=1").unwrap() < post.find("TOOL=1").unwrap());
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|op| matches!(op, HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn sys_init_frontend_supports_one_time_base_confirmation_and_stale_source_rejection() {
    use crate::frontend::{ExecutionOptions, FrontendService, ReviewRequest};
    let runtime = runtime(snapshot(
        PresetSourceKind::Overlay,
        Some("export PRE=1\n"),
        None,
    ));
    let host = runtime.host().clone();
    let context = runtime.context().clone();
    let mut trusted = FrontendService::new(runtime).into_trusted();
    let reviewed = trusted
        .review_with_code_confirmation(ReviewRequest::SysInit(request()))
        .await
        .unwrap();
    assert!(reviewed.report().plan.is_ready());
    let approved = reviewed.approve_after_human_confirmation().unwrap();
    trusted
        .apply(
            approved,
            ExecutionOptions::default(),
            &mut crate::runtime::NullObserver,
            &mut Interaction,
            &mut Vec::new(),
        )
        .await
        .unwrap();
    assert!(
        host.metadata(&context.shine_dir.join("trust.toml"))
            .await
            .is_err()
    );

    let before = CoreRuntime::new(
        host.clone(),
        context.clone(),
        snapshot(PresetSourceKind::Embedded, Some("before\n"), None),
    );
    let approval = approve_init(&before).await;
    let after = CoreRuntime::new(
        host.clone(),
        context,
        snapshot(PresetSourceKind::Embedded, Some("after\n"), None),
    );
    let since = host.operations().len();
    assert!(
        after
            .init_sys_profile_approved(request(), &approval)
            .await
            .is_err()
    );
    assert!(
        !host.operations()[since..]
            .iter()
            .any(|op| matches!(op, HostOperation::Write(_)))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sys_init_native_bash_and_zsh_load_complete_profiles_in_order_every_time() {
    for (shell, executable, rc) in [
        (crate::runtime::ShellType::Bash, "/bin/bash", ".bashrc"),
        (crate::runtime::ShellType::Zsh, "/bin/zsh", ".zshrc"),
    ] {
        if !Path::new(executable).exists() {
            continue;
        }
        let home =
            std::env::temp_dir().join(format!("shine-sys-init-native-{}", uuid::Uuid::new_v4()));
        let mut context = RuntimeContext::isolated(
            home.clone(),
            home.join(".state"),
            home.join("presets"),
            home.join("bin"),
            RuntimePlatform::Linux,
        );
        context.shell = shell;
        let runtime = CoreRuntime::new(
            InMemoryHost::new(),
            context,
            snapshot(
                PresetSourceKind::Embedded,
                Some("TRACE=\"${TRACE}pre>\"\ninit_function() { printf function; }\n"),
                Some("TRACE=\"${TRACE}post>\"\n"),
            ),
        );
        runtime
            .host()
            .put_file(home.join(rc), b"TRACE=\"${TRACE}user>\"\n".to_vec());
        apply(&runtime).await;
        std::fs::create_dir_all(home.join(".shine/profile")).unwrap();
        for relative in [
            rc,
            ".shine/profile/ubuntu-sys.pre.sh",
            ".shine/profile/ubuntu-sys.post.sh",
        ] {
            let bytes = runtime.host().read(&home.join(relative)).await.unwrap();
            std::fs::write(home.join(relative), bytes).unwrap();
        }
        let script =
            format!(". \"$HOME/{rc}\"; . \"$HOME/{rc}\"; printf '%s' \"$TRACE\"; init_function");
        let output = std::process::Command::new(executable)
            .args(["-f", "-c", &script])
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "pre>user>post>pre>user>post>function"
        );
    }
}

#[tokio::test]
async fn sys_init_supported_platforms_preserve_native_profile_paths() {
    for (platform, os, shell, paths, ext) in [
        (
            RuntimePlatform::Macos,
            "macos",
            crate::runtime::ShellType::Zsh,
            vec![".zshrc"],
            "sh",
        ),
        (
            RuntimePlatform::Linux,
            "arch",
            crate::runtime::ShellType::Zsh,
            vec![".zshrc"],
            "sh",
        ),
        (
            RuntimePlatform::Windows,
            "windows",
            crate::runtime::ShellType::PowerShell,
            vec![
                "Documents/PowerShell/Microsoft.PowerShell_profile.ps1",
                "Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1",
            ],
            "ps1",
        ),
    ] {
        let mut runtime = runtime(
            PresetSnapshot::builder(PresetSourceKind::Embedded)
                .file(format!("sys/{os}/shine.toml"), b"version = 2\n".to_vec())
                .file(
                    format!("sys/{os}/profile/base.pre.{ext}"),
                    b"echo ready\n".to_vec(),
                )
                .build(),
        );
        runtime.context_mut_for_test().platform = platform;
        runtime.context_mut_for_test().shell = shell;
        let req = SysInitPlanRequest {
            attached_only: false,
            migrate: false,
            os_id: os.into(),
        };
        if platform == RuntimePlatform::Windows {
            for path in &paths {
                runtime.host().put_file_with_mode(
                    runtime.context().home_dir.join(path),
                    "\u{feff}# user profile\r\n".as_bytes().to_vec(),
                    0o100600,
                );
            }
        }
        let plan = runtime.plan_sys_init(req.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        runtime
            .init_sys_profile_approved(req, &approval)
            .await
            .unwrap();
        for path in paths {
            if platform == RuntimePlatform::Windows {
                let path = runtime.context().home_dir.join(path);
                let bytes = runtime.host().read(&path).await.unwrap();
                assert!(bytes.starts_with("\u{feff}".as_bytes()));
                assert!(String::from_utf8(bytes).unwrap().contains("# user profile"));
                assert_eq!(
                    runtime.host().metadata(&path).await.unwrap().unix_mode,
                    Some(0o100600)
                );
            }
            assert!(
                runtime
                    .host()
                    .metadata(&runtime.context().home_dir.join(path))
                    .await
                    .is_ok(),
                "{path}"
            );
        }
    }
}

#[tokio::test]
async fn sys_init_pending_journal_review_does_not_request_profile_code_consent() {
    use crate::frontend::{FrontendService, ReviewRequest};
    let (mut runtime, _) = super::sys::interrupted_split_dns_install().await;
    runtime.context_mut_for_test().platform = RuntimePlatform::Macos;
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    let req = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "macos".into(),
    };
    let plan = runtime.plan_sys_init(req.clone()).await.unwrap();
    assert!(!plan.is_ready());
    assert!(
        plan.code_boundaries.is_empty(),
        "recovery blockers deliver no code"
    );
    let mut trusted = FrontendService::new(runtime).into_trusted();
    let review = trusted
        .review_with_code_confirmation(ReviewRequest::SysInit(req))
        .await
        .unwrap();
    assert!(review.report().plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "sys_recovery_required")
    }));
}

#[tokio::test]
async fn sys_init_arch_confirmation_uses_arch_item_snapshot_not_ubuntu() {
    use crate::frontend::{FrontendService, ReviewRequest};
    let preset = PresetSnapshot::builder(PresetSourceKind::External)
        .file(
            "sys/arch/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
detect = { kind = 'command', command = 'never-detect' }
install = { kind = 'package', provider = 'pacman', package = 'tool' }
[[items.shell]]
shells = ['bash']
phase = 'post'
fragment = 'profile/tool.sh'
"#
            .to_vec(),
        )
        .file("sys/arch/profile/tool.sh", b"export TOOL=arch\n".to_vec())
        .build();
    let runtime = runtime(preset);
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        enabled_tool_manifest("arch", ""),
    );
    // The legacy platform-only query assumes Ubuntu; an explicit operation must not use it.
    assert!(
        runtime
            .external_code_requirements("sys/tool")
            .await
            .is_err()
    );
    let requirements = runtime
        .external_code_requirements_for_os("sys/tool", "arch")
        .await
        .unwrap();
    assert_eq!(requirements.requirements.len(), 1);
    let req = SysInitPlanRequest {
        attached_only: false,
        migrate: false,
        os_id: "arch".into(),
    };
    assert!(!runtime.plan_sys_init(req.clone()).await.unwrap().is_ready());
    let mut trusted = FrontendService::new(runtime).into_trusted();
    let review = trusted
        .review_with_code_confirmation(ReviewRequest::SysInit(req))
        .await
        .unwrap();
    assert!(review.report().plan.is_ready());
}

#[tokio::test]
async fn sys_init_reports_other_shell_loader_removal_as_an_update() {
    let mut runtime = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("export BASE=1\n"),
        None,
    ));
    apply(&runtime).await;
    let bash = runtime.context().home_dir.join(".bashrc");
    let old_bash = runtime.host().read(&bash).await.unwrap();
    runtime.context_mut_for_test().shell = crate::runtime::ShellType::Zsh;
    apply(&runtime).await;
    runtime.host().put_file(&bash, old_bash);
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Updated
    );
    assert!(
        !String::from_utf8(runtime.host().read(&bash).await.unwrap())
            .unwrap()
            .contains("shine ubuntu sys")
    );
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Skipped
    );
}

#[tokio::test]
async fn sys_init_interrupted_publication_retries_without_software_or_recovery_state() {
    for fail_path in [
        ".shine/profile/ubuntu-sys.pre.sh",
        ".shine/profile/ubuntu-sys.post.sh",
        ".bashrc",
    ] {
        let runtime = runtime(snapshot(
            PresetSourceKind::Embedded,
            Some("pre\n"),
            Some("post\n"),
        ));
        let approval = approve_init(&runtime).await;
        runtime
            .host()
            .fail_write_after(runtime.context().home_dir.join(fail_path), 0);
        let error = runtime
            .init_sys_profile_approved(request(), &approval)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("some profile files may already have changed")
        );
        apply(&runtime).await;
        for (phase, expected) in [("pre", b"pre\n".as_slice()), ("post", b"post\n".as_slice())] {
            let path = runtime
                .context()
                .home_dir
                .join(format!(".shine/profile/ubuntu-sys.{phase}.sh"));
            assert!(
                runtime
                    .host()
                    .read(&path)
                    .await
                    .unwrap()
                    .ends_with(expected)
            );
        }
        for file in [
            "sys-manifest.toml",
            crate::runtime::SYS_OPERATION_JOURNAL_FILE,
        ] {
            assert!(
                runtime
                    .host()
                    .metadata(&runtime.context().shine_dir.join(file))
                    .await
                    .is_err()
            );
        }
        assert_eq!(
            apply(&runtime).await.status,
            crate::runtime::SysItemStatus::Skipped
        );
    }
}

#[tokio::test]
async fn sys_init_rejects_invalid_manifests_and_post_fragment_before_publication() {
    for bytes in [
        None,
        Some(b"invalid".to_vec()),
        Some(b"version = 999\n".to_vec()),
    ] {
        let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("sys/ubuntu/profile/base.pre.sh", b"pre\n".to_vec());
        if let Some(bytes) = bytes {
            builder = builder.file("sys/ubuntu/shine.toml", bytes);
        }
        let runtime = runtime(builder.build());
        assert!(runtime.plan_sys_init(request()).await.is_err());
        assert!(
            runtime
                .host()
                .operations()
                .iter()
                .all(|op| matches!(op, HostOperation::Read(_)))
        );
    }
    let preset = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
detect = { kind = 'path', path = '$HOME/.present' }
install = { kind = 'package', provider = 'apt', package = 'tool' }
[[items.shell]]
shells = ['bash']
phase = 'post'
fragment = 'profile/tool.sh'
"#
            .to_vec(),
        )
        .file("sys/ubuntu/profile/base.pre.sh", b"pre\n".to_vec())
        .file("sys/ubuntu/profile/tool.sh", vec![0xff])
        .build();
    let runtime = runtime(preset);
    runtime.host().put_file(
        runtime.context().shine_dir.join("sys-manifest.toml"),
        enabled_tool_manifest("ubuntu", ""),
    );
    let error = runtime.plan_sys_init(request()).await.unwrap_err();
    assert!(format!("{error:#}").contains("not UTF-8"));
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|op| matches!(op, HostOperation::Write(_) | HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn sys_init_and_bootstrap_reuse_composition_without_changing_init_receipts() {
    let preset = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
detect = { kind = 'path', path = '$HOME/.present' }
install = { kind = 'package', provider = 'apt', package = 'tool' }
[[items.shell]]
shells = ['bash']
phase = 'post'
path = '$HOME/tool/bin'
"#
            .to_vec(),
        )
        .file(
            "sys/ubuntu/profile/base.pre.sh",
            b"export BASE=1\n".to_vec(),
        )
        .build();
    let runtime = runtime(preset);
    runtime
        .host()
        .put_file(runtime.context().home_dir.join(".present"), Vec::new());
    apply(&runtime).await;
    let req = SysBootstrapPlanRequest {
        os_id: "ubuntu".into(),
        item_ids: vec!["tool".into()],
        sys_shell: "bash".into(),
        input_versions: PlanningInputVersions::default(),
    };
    let plan = runtime.plan_sys_bootstrap(req.clone()).await.unwrap();
    runtime
        .run_sys_bootstrap_approved(
            req,
            &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            &mut Interaction,
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap();
    let manifest_path = runtime.context().shine_dir.join("sys-manifest.toml");
    let manifest = runtime.host().read(&manifest_path).await.unwrap();
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Skipped
    );
    assert_eq!(runtime.host().read(&manifest_path).await.unwrap(), manifest);
}

#[tokio::test]
async fn refresh_rejects_linked_script_without_following_it() {
    let rt = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("echo ok\n"),
        None,
    ));
    apply(&rt).await;
    let path = rt
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.pre.sh");
    let target = path.with_extension("private");
    rt.host().rename(&path, &target).await.unwrap();
    rt.host().symlink(&target, &path).await.unwrap();
    let since = rt.host().operations().len();
    assert!(rt.plan_sys_init(request()).await.is_err());
    assert!(
        !rt.host().operations()[since..]
            .iter()
            .any(|op| matches!(op,HostOperation::Read(p) if p==&target))
    );
}

#[tokio::test]
async fn sys_init_rejects_nonfile_phase_inputs_during_review() {
    for filename in ["ubuntu-sys.pre.sh", "ubuntu-sys.post.sh"] {
        let runtime = runtime(snapshot(PresetSourceKind::Embedded, Some("pre"), None));
        let approval = approve_init(&runtime).await;
        let path = runtime
            .context()
            .home_dir
            .join(".shine/profile")
            .join(filename);
        runtime.host().create_dir_all(&path).await.unwrap();
        let since = runtime.host().operations().len();
        let err = runtime.plan_sys_init(request()).await.unwrap_err();
        assert!(format!("{err:#}").contains(filename), "{err:#}");
        assert!(
            runtime
                .init_sys_profile_approved(request(), &approval)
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
async fn shell_completion_keeps_existing_sys_post_last() {
    let mut runtime = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("pre"),
        Some("post"),
    ));
    let rc = runtime.context().home_dir.join(".bashrc");
    runtime.context_mut_for_test().shell_config_paths = vec![rc.clone()];
    runtime.host().put_file(&rc, b"# personal\n".to_vec());
    apply(&runtime).await;
    runtime.install_shell_completion(false).await.unwrap();
    let contents = String::from_utf8(runtime.host().read(&rc).await.unwrap()).unwrap();
    assert!(
        contents.find("# >>> shine >>>").unwrap()
            < contents.find("# >>> shine ubuntu sys post >>>").unwrap()
    );
    assert!(
        contents
            .trim_end()
            .ends_with("# <<< shine ubuntu sys post <<<")
    );
    assert_eq!(
        apply(&runtime).await.status,
        crate::runtime::SysItemStatus::Skipped
    );
}

#[tokio::test]
async fn foreign_refresh_never_replaces_another_owners_personal_edits() {
    let a = runtime(snapshot(
        PresetSourceKind::Embedded,
        Some("export MODE=A\n# shared\n"),
        None,
    ));
    apply(&a).await;
    let mut ctx = a.context().clone();
    ctx.shine_dir = ctx.home_dir.join("second-config");
    let b = CoreRuntime::new(
        a.host().clone(),
        ctx,
        snapshot(
            PresetSourceKind::Embedded,
            Some("export MODE=B\n# shared\n"),
            None,
        ),
    );
    let path = a
        .context()
        .home_dir
        .join(".shine/profile/ubuntu-sys.pre.sh");
    let mut personal = a.host().read(&path).await.unwrap();
    personal.extend_from_slice(b"echo mine\n");
    a.host().put_file(&path, personal.clone());
    assert!(!b.plan_sys_init(request()).await.unwrap().is_ready());
    let journal = a.context().shine_dir.join("sys-operation-journal.toml");
    a.host().put_file(&journal, b"pending".to_vec());
    assert!(!b.plan_sys_init(request()).await.unwrap().is_ready());
    assert_eq!(a.host().read(&path).await.unwrap(), personal);
}
