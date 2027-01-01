//! App planning regressions.
use super::*;

#[track_caller]
fn assert_step_diagnostic(plan: &PlanV1, action: PlanActionV1, code: &str) {
    assert!(
        plan.steps.iter().any(|step| step.action == action
            && step.diagnostic_codes.iter().any(|actual| actual == code)),
        "missing {action:?} step with diagnostic {code}"
    );
}

#[tokio::test]
async fn modified_generated_file_stops_before_generator_input_and_relocation_planning() {
    let (mut runtime, request, previous, desired, backup) =
        generated_relocation_fixture(false).await;
    runtime.host().put_file(&previous, b"user-edit".to_vec());
    runtime.context_mut_for_test().env.remove("ENABLE");
    let since = runtime.host().operations().len();
    let plan = runtime.plan_apps(request).await.unwrap();
    assert!(plan.is_ready(), "{plan:?}");
    assert!(plan.steps.iter().any(|step| {
        step.target == "app/demo"
            && step.resource.as_deref() == Some("config.toml")
            && step.action == PlanActionV1::Preserve
            && step.diagnostic_codes == ["app_user_modified"]
    }));
    assert!(plan.code_boundaries.is_empty());
    assert!(
        !plan
            .steps
            .iter()
            .any(|step| step.action == PlanActionV1::Execute)
    );
    for path in [&previous, &desired, &backup] {
        for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
            assert!(
                !plan
                    .permissions
                    .required
                    .contains(&PermissionV1::Filesystem {
                        access,
                        path: review_path(runtime.context(), path),
                    })
            );
        }
    }
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|operation| { matches!(operation, HostOperation::Read(_)) })
    );
}

#[tokio::test]
async fn app_approval_rejects_only_executable_intent_changing() {
    let snapshot = |executable| {
        PresetSnapshot::builder(PresetSourceKind::External)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .file_with_executable("app/demo/helper", b"helper".to_vec(), executable)
            .build()
    };
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let reviewed = runtime(snapshot(false))
        .plan_apps(request.clone())
        .await
        .unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&reviewed).unwrap();
    let changed = runtime(snapshot(true)).plan_apps(request).await.unwrap();
    assert_eq!(reviewed.permissions, changed.permissions);
    assert_ne!(reviewed.inputs.preset, changed.inputs.preset);
    assert!(approval.validate(&changed).is_err());
}

#[tokio::test]
async fn app_plan_is_pure_ready_and_payload_free() {
    let snapshot = static_copy_app_snapshot(b"secret-looking-content");
    let runtime = runtime(snapshot);
    let host = runtime.host().clone();
    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
        .await
        .unwrap();
    assert!(plan.is_ready());
    assert!(
        plan.steps
            .iter()
            .any(|step| step.action == PlanActionV1::Create)
    );
    for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
        assert!(
            plan.permissions
                .required
                .contains(&PermissionV1::Filesystem {
                    access,
                    path: "shine:app-operation-journal.toml".to_string(),
                })
        );
    }
    let encoded = serde_json::to_string(&plan).unwrap();
    assert!(!encoded.contains("secret-looking-content"));
    assert!(!host.operations().iter().any(|operation| matches!(
        operation,
        crate::runtime::HostOperation::Write(_)
            | crate::runtime::HostOperation::Remove(_)
            | crate::runtime::HostOperation::Run { .. }
            | crate::runtime::HostOperation::ApplySplitDns { .. }
    )));
}

#[tokio::test]
async fn unrestricted_opaque_code_is_added_only_when_app_code_is_triggered() {
    let opaque = PermissionV1::OpaqueCode {
        scope: OpaqueCodeScopeV1::Unrestricted,
    };
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let static_snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .build();
    let static_plan = runtime(static_snapshot)
        .plan_apps(request.clone())
        .await
        .unwrap();
    assert!(static_plan.is_ready());
    assert!(!static_plan.permissions.required.contains(&opaque));

    let executable_snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\npost_install = { script = 'setup.sh' }\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .file("app/demo/setup.sh", b"#!/bin/sh\n".to_vec())
            .build();
    let executable_plan = runtime(executable_snapshot)
        .plan_apps(request)
        .await
        .unwrap();
    assert!(executable_plan.is_ready(), "{executable_plan:?}");
    assert!(executable_plan.permissions.required.contains(&opaque));
}

#[tokio::test]
async fn app_script_hook_is_bound_into_the_parent_plan() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\npost_upgrade = { script = 'refresh.ts', runtime = 'bun', env = [{ source = 'TOKEN', sensitivity = 'plain' }, { source = 'OPTIONAL_TOKEN', sensitivity = 'secret' }] }\n[permissions]\nschema_version = 1\nfilesystem = [{ access = ['execute'], base = 'preset', path = 'refresh.ts' }]\nnetwork = [{ scope = 'any' }]\ncommands = ['bun']\nenvironment = [{ name = 'TOKEN', sensitivity = 'plain' }, { name = 'OPTIONAL_TOKEN', sensitivity = 'secret' }]\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"updated".to_vec())
            .file("app/demo/refresh.ts", b"export {};".to_vec())
            .build();
    let mut runtime = runtime(snapshot);
    runtime
        .context_mut_for_test()
        .env
        .insert("TOKEN".to_string(), "secret-looking-value".to_string());
    seed_static_copy_app(&runtime, b"managed", None).await;

    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
        .await
        .unwrap();

    assert!(plan.is_ready());
    assert!(plan.permissions.required.contains(&PermissionV1::Command {
        program: "bun".to_string(),
    }));
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Execute,
                path: "preset:refresh.ts".to_string(),
            })
    );
    assert!(
        plan.author_capabilities
            .iter()
            .any(|permission| matches!(permission, PermissionV1::Network { .. }))
    );
    assert!(plan.steps.iter().any(|step| {
        step.resource.as_deref() == Some("hook:0") && step.action == PlanActionV1::Execute
    }));
    let encoded = serde_json::to_string(&plan).unwrap();
    assert!(!encoded.contains("secret-looking-value"));
    assert_eq!(plan.operation, PlanOperationV1::Upgrade);
}

#[tokio::test]
async fn legacy_overlay_metadata_blocks_recursive_artifact_hook_before_trust() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .overlay_file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo'\npost_install = { command = 'shine', args = ['app', 'artifact', 'apply', 'demo'] }\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .build();
    let runtime = runtime(snapshot);

    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
        .await
        .unwrap();

    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .iter()
                .any(|code| code == "app_legacy_overlay_metadata")
    }));
    assert!(!plan.permissions.required.contains(&PermissionV1::Command {
        program: "shine".to_string(),
    }));
}

#[tokio::test]
async fn missing_permission_and_secret_identity_fail_closed() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .file("app/demo/shine.toml", b"dest = '~/.config/demo'\n[[files]]\nsource = 'config.toml'\ngenerator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'TOKEN', sensitivity = 'plain' }], when_env = 'TOKEN' }\n".to_vec())
            .file("app/demo/config.toml", b"fallback".to_vec())
            .file("app/demo/gen.ts", b"process.stdout.write('x')".to_vec())
            .build();
    let mut runtime = runtime(snapshot);
    runtime
        .context_mut_for_test()
        .env
        .insert("TOKEN".to_string(), "plaintext".to_string());
    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
        .await
        .unwrap();
    assert!(!plan.is_ready());
    let encoded = serde_json::to_string(&plan).unwrap();
    assert!(!encoded.contains("plaintext"));
}

#[tokio::test]
async fn secret_inputs_require_opaque_versions_and_never_serialize_values() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            br#"dest = '~/.config/demo'
[permissions]
schema_version = 1
filesystem = [{ access = ['execute'], base = 'preset', path = 'gen.ts' }]
commands = ['bun']
environment = [{ name = 'TOKEN', sensitivity = 'secret' }]
[[files]]
source = 'config.toml'
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'TOKEN', sensitivity = 'secret' }], when_env = 'TOKEN' }
"#
            .to_vec(),
        )
        .file("app/demo/config.toml", b"fallback".to_vec())
        .file(
            "app/demo/gen.ts",
            b"process.stdout.write('generated')".to_vec(),
        )
        .build();
    let mut runtime = runtime(snapshot);
    runtime
        .context_mut_for_test()
        .env
        .insert("TOKEN".to_string(), "top-secret-value".to_string());
    let mut request = app_request(LifecycleOperation::Install, Some("demo"));

    let missing = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(!missing.is_ready());
    assert!(
        missing
            .permissions
            .uncomputable_codes
            .contains("secret_input_identity_unavailable")
    );

    request
        .input_versions
        .insert_secret_version("TOKEN", OpaqueSecretVersion::new("vault-revision-7"));
    assert!(!format!("{:?}", request.input_versions).contains("vault-revision-7"));
    let ready = runtime.plan_apps(request).await.unwrap();
    assert!(ready.is_ready());
    let encoded = serde_json::to_string(&ready).unwrap();
    assert!(!encoded.contains("top-secret-value"));
    assert!(!encoded.contains("vault-revision-7"));
}

#[tokio::test]
async fn generator_fallback_plans_only_the_selected_script_and_input() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            br#"dest = '~/.config/demo'
[permissions]
schema_version = 1
[[files]]
source = 'config.txt'
generator = { script = 'remote.ts', runtime = 'bun', env = [{ source = 'URL', sensitivity = 'secret' }], when_env = 'URL', auto = false, fallback = { script = 'local.ts', runtime = 'bun', env = [{ source = 'CACHE', sensitivity = 'plain' }], when_env = 'CACHE', auto = false } }
"#
            .to_vec(),
        )
        .file("app/demo/config.txt", b"static".to_vec())
        .file("app/demo/remote.ts", b"process.stdout.write('remote')".to_vec())
        .file("app/demo/local.ts", b"process.stdout.write('local')".to_vec())
        .build();
    let mut runtime = runtime(snapshot);
    let mut request = app_request(LifecycleOperation::Install, Some("demo"));
    let executes = |plan: &PlanV1, script: &str| {
        plan.permissions
            .required
            .contains(&PermissionV1::Filesystem {
                access: FilesystemAccessV1::Execute,
                path: format!("preset:{script}"),
            })
    };
    let static_plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(static_plan.is_ready());
    assert!(!executes(&static_plan, "remote.ts"));
    assert!(!executes(&static_plan, "local.ts"));

    runtime
        .context_mut_for_test()
        .env
        .insert("CACHE".into(), "/tmp/cache".into());
    let local = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(local.is_ready(), "{local:?}");
    assert!(executes(&local, "local.ts"));
    assert!(!executes(&local, "remote.ts"));
    assert!(
        !local
            .permissions
            .required
            .contains(&PermissionV1::Environment {
                name: "URL".into(),
                sensitivity: EnvironmentSensitivityV1::Secret,
            })
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&local).unwrap();

    runtime
        .context_mut_for_test()
        .env
        .insert("URL".into(), "https://example.invalid".into());
    let missing_identity = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(
        missing_identity
            .permissions
            .uncomputable_codes
            .contains("secret_input_identity_unavailable")
    );
    request
        .input_versions
        .insert_secret_version("URL", OpaqueSecretVersion::new("url-version"));
    let remote = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(remote.is_ready(), "{remote:?}");
    assert!(executes(&remote, "remote.ts"));
    assert!(!executes(&remote, "local.ts"));
    let since = runtime.host().operations().len();
    let error = install_app_approved(&runtime, request, &approval)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PermissionSetChanged)
    );
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
}

fn gated_template_snapshot(with_sibling: bool) -> PresetSnapshot {
    let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
    let (secret_declaration, sibling) = if with_sibling {
        builder = builder.file("app/demo/label", b"@@LABEL@@".to_vec());
        (
            ", { name = 'TOKEN', sensitivity = 'secret' }",
            "[[files]]\nsource='label'\ntransforms=['template']",
        )
    } else {
        ("", "")
    };
    builder
        .file(
            "app/demo/shine.toml",
            format!(r#"dest = '~/.config/demo'
[permissions]
schema_version = 1
commands = ['bun']
filesystem = [{{ access = ['execute'], base = 'preset', path = 'gen.ts' }}]
environment = [{{ name = 'LABEL', sensitivity = 'plain' }}{secret_declaration}]
[[files]]
source = 'config.txt'
transforms = ['template']
generator = {{ script = 'gen.ts', runtime = 'bun', env = [{{ source = 'TOKEN', sensitivity = 'secret' }}], when_env = 'TOKEN' }}
{sibling}
"#).into_bytes(),
        )
        .file("app/demo/config.txt", b"fallback for @@LABEL@@".to_vec())
        .file("app/demo/gen.ts", b"process.stdout.write('generated @@LABEL@@')".to_vec())
        .build()
}

#[tokio::test]
async fn new_upgrade_fallback_requires_the_gate_to_remain_missing() {
    let snapshot = gated_template_snapshot(true);
    let mut rt = runtime(snapshot.clone());
    rt.context_mut_for_test()
        .env
        .insert("LABEL".into(), "demo".into());
    let path = rt.context().home_dir.join(".config/demo/config.txt");
    let manifest = seed_app_copies(
        &rt,
        &[
            ("app/retired/old", &path, b"old"),
            ("app/demo/old", &path.with_file_name("old"), b"keep"),
        ],
    )
    .await;
    let mut batch = app_request(LifecycleOperation::Upgrade, None);
    batch.prune_stale = true;
    let fallback = rt.plan_apps(batch.clone()).await.unwrap();
    assert!(fallback.code_boundaries.is_empty());
    let approval = PlanApprovalV1::for_reviewed_plan(&fallback).unwrap();
    let mut context = rt.context().clone();
    context.env.insert("TOKEN".into(), "new".into());
    let triggered = CoreRuntime::new(rt.host().clone(), context, snapshot.clone());
    let mut with_secret = batch.clone();
    let missing = triggered.plan_apps(with_secret.clone()).await.unwrap();
    assert!(!missing.is_ready());
    assert!(
        missing
            .permissions
            .uncomputable_codes
            .contains("secret_input_identity_unavailable")
    );
    with_secret
        .input_versions
        .insert_secret_version("TOKEN", OpaqueSecretVersion::new("new-version"));
    let since = rt.host().operations().len();
    assert!(
        triggered
            .plan_apps(with_secret.clone())
            .await
            .unwrap()
            .is_ready()
    );
    assert!(upgrade(&triggered, with_secret, &approval).await.is_err());
    assert_only_reads_and_locks(&rt.host().operations()[since..]);
    assert_eq!(app_manifest(&rt).await, manifest);
    assert_eq!(rt.host().read(&path).await.unwrap(), b"old");
    upgrade(&rt, batch.clone(), &approval).await.unwrap();
    assert_eq!(
        rt.host().read(&path.with_file_name("label")).await.unwrap(),
        b"demo"
    );
    let repeat = rt.plan_apps(batch.clone()).await.unwrap();
    assert!(
        repeat.is_ready(),
        "{:?}",
        repeat.permissions.uncomputable_codes
    );
    assert!(repeat.code_boundaries.is_empty());
    let report = upgrade(&rt, batch.clone(), &approval_for(&repeat))
        .await
        .unwrap();
    assert!(report.updated_categories.is_empty());
    let mut changed = rt.context().clone();
    changed.env.insert("LABEL".into(), "different".into());
    let changed = CoreRuntime::new(rt.host().clone(), changed, snapshot);
    let changed_plan = changed.plan_apps(batch).await.unwrap();
    assert!(!changed_plan.is_ready());
    assert!(
        changed_plan
            .permissions
            .uncomputable_codes
            .contains("secret_input_identity_unavailable")
    );
    assert!(
        repeat
            .steps
            .iter()
            .any(|s| s.resource.as_deref() == Some("config.txt") && s.action == PlanActionV1::None)
    );
    assert_eq!(rt.host().read(&path).await.unwrap(), b"fallback for demo");
    assert_eq!(
        app_manifest(&rt).await.find_by_dest(&path).unwrap().source,
        "app/demo/config.txt"
    );
    assert!(rt.host().process_requests().is_empty());
    assert_no_app_journal(&rt).await;
}

#[tokio::test]
async fn triggered_generator_binds_the_output_template_inputs() {
    // Only the post-generation transform reads LABEL. No sibling can bind it for us.
    let mut rt = runtime(gated_template_snapshot(false));
    let path = rt.context().home_dir.join(".config/demo/config.txt");
    seed_app_copies(&rt, &[("app/demo/config.txt", &path, b"old")]).await;
    rt.context_mut_for_test().env.extend([
        ("TOKEN".into(), "enabled".into()),
        ("LABEL".into(), "before".into()),
    ]);
    let mut request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    request
        .input_versions
        .insert_secret_version("TOKEN", OpaqueSecretVersion::new("same-version"));
    let approval = review_and_approve_app(&rt, &request).await;
    rt.context_mut_for_test()
        .env
        .insert("LABEL".into(), "after".into());
    let since = rt.host().operations().len();
    let changed = rt.plan_apps(request.clone()).await.unwrap();
    assert_ne!(changed.fingerprint().unwrap(), approval.plan_fingerprint);
    let error = upgrade(&rt, request, &approval).await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_only_reads_and_locks(&rt.host().operations()[since..]);
}

#[tokio::test]
async fn approved_app_install_rechecks_generator_gate_before_writing_fallback() {
    let mut runtime = runtime(gated_template_snapshot(false));
    runtime
        .context_mut_for_test()
        .env
        .insert("LABEL".into(), "demo".into());
    let destination = runtime.context().home_dir.join(".config/demo/config.txt");
    let backup = crate::install::backup_path(&destination);
    runtime.host().put_file(&destination, b"original".to_vec());
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    assert!(plan.code_boundaries.is_empty());
    assert_file_permissions(&runtime, &plan, &[(FilesystemAccessV1::Write, &backup)]);

    let mut context = runtime.context().clone();
    context.env.insert("TOKEN".into(), "new-value".into());
    let changed = CoreRuntime::new(runtime.host().clone(), context, runtime.presets().clone());
    let mut changed_request = request.clone();
    changed_request
        .input_versions
        .insert_secret_version("TOKEN", OpaqueSecretVersion::new("new-version"));
    let changed_plan = changed.plan_apps(changed_request.clone()).await.unwrap();
    assert!(changed_plan.is_ready(), "{changed_plan:?}");
    let since = changed.host().operations().len();
    let error = install_app_approved(&changed, changed_request, &approval)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PermissionSetChanged)
    );
    assert_only_reads_and_locks(&changed.host().operations()[since..]);

    install_app_approved(&runtime, request.clone(), &approval)
        .await
        .unwrap();
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        b"fallback for demo"
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), b"original");
    runtime.host().remove_file(&destination).await.unwrap();
    let restored_approval = review_and_approve_app(&runtime, &request).await;
    install_app_approved(&runtime, request, &restored_approval)
        .await
        .unwrap();
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        b"fallback for demo"
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), b"original");
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|operation| matches!(operation, HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn app_user_modification_is_preserved_unless_force_is_bound() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime
        .host()
        .put_file(&destination, b"user-edited".to_vec());
    put_copy_receipt(&runtime, &destination, b"desired", None);
    let request = app_request(LifecycleOperation::Install, Some("demo"));

    let preserved = runtime.plan_apps(request.clone()).await.unwrap();
    assert_step_diagnostic(&preserved, PlanActionV1::Preserve, "app_user_modified");
    let forced = runtime
        .plan_apps(AppPlanRequest {
            force: true,
            ..request
        })
        .await
        .unwrap();
    assert_step_diagnostic(
        &forced,
        PlanActionV1::Update,
        "app_user_modification_override",
    );
    assert_ne!(
        preserved.fingerprint().unwrap(),
        forced.fingerprint().unwrap()
    );
}

#[tokio::test]
async fn app_plan_fingerprint_binds_manifest_and_live_state() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let initial = runtime.plan_apps(request.clone()).await.unwrap();
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime.host().put_file(&destination, b"foreign".to_vec());
    let changed = runtime.plan_apps(request).await.unwrap();
    assert_ne!(initial.inputs.state, changed.inputs.state);
    assert_ne!(
        initial.fingerprint().unwrap(),
        changed.fingerprint().unwrap()
    );
}

#[tokio::test]
async fn app_upgrade_permissions_exclude_current_files_and_bind_their_state() {
    let metadata = br#"dest = '~/.config/demo'
[permissions]
schema_version = 1
administrator = true
environment = [{ name = 'SOURCE', sensitivity = 'plain' }]
[[files]]
source = 'changed'
[[files]]
source = 'current'
[[files]]
source = 'manual'
requires_admin = true
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
[[files]]
source = 'saved'
transforms = ['template']
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
[[files]]
source = 'pending'
transforms = ['template']
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
[[files]]
source = 'config.json'
requires_admin = true
install_mode = 'json-merge'
managed_keys = ['owned']
"#;
    let json = br#"{"owned":1,"personal":true}"#;
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", metadata.to_vec())
        .file("app/demo/changed", b"next".to_vec())
        .file("app/demo/current", b"current".to_vec())
        .file("app/demo/manual", b"fallback".to_vec())
        .file("app/demo/saved", b"@@MISSING@@".to_vec())
        .file("app/demo/pending", b"@@MISSING@@".to_vec())
        .file(
            "app/demo/gen.ts",
            b"process.stdout.write('generated')".to_vec(),
        )
        .file("app/demo/config.json", br#"{"owned":1}"#.to_vec())
        .build();
    let runtime = runtime(snapshot);
    let host = runtime.host();
    let root = runtime.context().home_dir.join(".config/demo");
    let destination = root.join("config.json");
    host.put_file(&destination, json.to_vec());
    let mut entries = vec![json_entry("config.json", &destination, "owned", json)];
    for (name, bytes) in [
        ("changed", b"previous".as_slice()),
        ("current", b"current"),
        ("manual", b"generated"),
        ("saved", b"last-good"),
    ] {
        let destination = root.join(name);
        host.put_file(&destination, bytes.to_vec());
        entries.push(copy_entry(&format!("app/demo/{name}"), &destination, bytes));
    }
    put_raw_app_manifest(
        &runtime,
        &AppManifest {
            schema_version: APP_MANIFEST_SCHEMA_VERSION,
            entries,
        },
    );
    let request = app_request(LifecycleOperation::Upgrade, None);
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    for resource in ["current", "manual", "saved", "pending", "config.json"] {
        let path = review_path(runtime.context(), &root.join(resource));
        assert!(!plan.permissions.required.iter().any(|p| matches!(p,
            PermissionV1::Filesystem { path: observed, .. } if observed == &path)));
    }
    assert_file_permissions(
        &runtime,
        &plan,
        &[(FilesystemAccessV1::Write, &root.join("changed"))],
    );
    assert!(plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_manual_refresh_required")
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    host.put_file(root.join("current"), b"user edit".to_vec());
    let changed_state = runtime.plan_apps(request.clone()).await.unwrap();
    assert_ne!(
        plan.fingerprint().unwrap(),
        changed_state.fingerprint().unwrap()
    );
    assert!(upgrade(&runtime, request.clone(), &approval).await.is_err());
    host.put_file(root.join("current"), b"current".to_vec());
    upgrade_with(
        &runtime,
        request.clone(),
        &approval,
        &mut NoAdminInteraction,
    )
    .await
    .unwrap();
    assert_eq!(host.read(&destination).await.unwrap(), json);
    assert_eq!(host.read(&root.join("manual")).await.unwrap(), b"generated");
    let (saved, pending) = (root.join("saved"), root.join("pending"));
    assert_eq!(host.read(&saved).await.unwrap(), b"last-good");
    assert!(host.metadata(&pending).await.unwrap_err().is_not_found());
    assert_eq!(host.read(&root.join("changed")).await.unwrap(), b"next");
    assert!(!host.operations().iter().any(|op| {
        matches!(op, HostOperation::Run { .. })
            || matches!(op, HostOperation::Write(path) | HostOperation::Remove(path) if path == &saved || path == &pending)
    }));
    let current_plan = runtime.plan_apps(request).await.unwrap();
    assert!(current_plan.permissions.required.is_empty());
}

#[tokio::test]
async fn app_managed_update_blocks_an_occupied_transaction_rollback_path() {
    let snapshot = static_copy_app_snapshot(b"next-managed");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime
        .host()
        .put_file(&destination, b"previous-managed".to_vec());
    runtime.host().put_file(
        crate::action::managed_file_rollback_path(&destination),
        b"foreign".to_vec(),
    );
    put_copy_receipt(&runtime, &destination, b"previous-managed", None);
    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert_step_diagnostic(&plan, PlanActionV1::Blocked, "app_update_rollback_occupied");
}

#[tokio::test]
async fn app_snapshot_plans_keep_category_observations_separate() {
    let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
    for category in ["first", "second"] {
        builder = builder
            .file(
                format!("app/{category}/shine.toml"),
                format!(
                    r#"dest = '~/.config/{category}'
[permissions]
schema_version = 1
filesystem = [{{ access = ['execute'], base = 'preset', path = 'gen.ts' }}]
commands = ['bun']
environment = [{{ name = 'SOURCE', sensitivity = 'plain' }}]
[[files]]
source = 'generated.txt'
generator = {{ script = 'gen.ts', runtime = 'bun', env = [{{ source = 'SOURCE', sensitivity = 'plain' }}], when_env = 'SOURCE' }}
"#
                )
                .into_bytes(),
            )
            .file(
                format!("app/{category}/generated.txt"),
                b"fallback".to_vec(),
            )
            .file(
                format!("app/{category}/gen.ts"),
                b"process.stdout.write('generated')".to_vec(),
            );
    }
    let mut runtime = runtime(builder.build());
    runtime
        .context_mut_for_test()
        .env
        .insert("SOURCE".into(), "value".into());
    // Only one category has been invoked before; these observations differ.
    runtime
        .host()
        .create_dir_all(&runtime.context().shine_dir.join("runtime/app/first"))
        .await
        .unwrap();
    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Install, None))
        .await
        .unwrap();
    assert!(plan.is_ready());
    for category in ["first", "second"] {
        let target = format!("app/{category}");
        let steps: Vec<_> = plan
            .steps
            .iter()
            .filter(|step| step.target == target)
            .collect();
        let create = steps
            .iter()
            .position(|step| step.resource.as_deref() == Some("generator-runtime:gen.ts"))
            .unwrap();
        let execute = steps
            .iter()
            .position(|step| step.action == PlanActionV1::Execute)
            .unwrap();
        let cleanup = steps
            .iter()
            .position(|step| step.resource.as_deref() == Some("generator-runtime:gen.ts:cleanup"))
            .unwrap();
        assert!(create < execute && execute < cleanup);
    }
}

#[tokio::test]
async fn app_refresh_plan_is_payload_free_and_rejects_changed_destination() {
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
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
"#
                .to_vec(),
            )
            .file("app/demo/generated.txt", b"fallback".to_vec())
            .file("app/demo/gen.ts", b"process.stdout.write('generated')".to_vec())
            .build();
    let mut runtime = runtime(snapshot);
    runtime
        .context_mut_for_test()
        .env
        .insert("SOURCE".to_string(), "sensitive-source-value".to_string());
    let destination = runtime
        .context()
        .home_dir
        .join(".config/demo/generated.txt");
    runtime.host().put_file(&destination, b"installed".to_vec());
    put_raw_app_manifest(
        &runtime,
        &AppManifest {
            schema_version: APP_MANIFEST_SCHEMA_VERSION,
            entries: vec![copy_entry(
                "app/demo/generated.txt",
                &destination,
                b"installed",
            )],
        },
    );
    let request = AppRefreshPlanRequest {
        category: "demo".to_string(),
        file: None,
        force: false,
        input_versions: PlanningInputVersions::default(),
    };

    let plan = runtime.plan_app_refresh(request.clone()).await.unwrap();
    assert_eq!(plan.operation, PlanOperationV1::AppRefresh);
    assert!(plan.is_ready());
    let step_index = |action, resource| {
        plan.steps
            .iter()
            .position(|step| step.action == action && step.resource.as_deref() == Some(resource))
            .unwrap()
    };
    let materialize = step_index(PlanActionV1::Create, "generator-runtime:gen.ts");
    let execute = step_index(PlanActionV1::Execute, "generator:generated.txt");
    let cleanup = step_index(PlanActionV1::Remove, "generator-runtime:gen.ts:cleanup");
    assert!(materialize < execute && execute < cleanup);
    for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
        assert!(
            plan.permissions
                .required
                .contains(&PermissionV1::Filesystem {
                    access,
                    path: "shine:runtime/app/demo".to_string(),
                })
        );
    }
    assert!(
        !serde_json::to_string(&plan)
            .unwrap()
            .contains("sensitive-source-value")
    );

    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().put_file(&destination, b"changed".to_vec());
    let mut observer = crate::runtime::NullObserver;
    let error = runtime
        .refresh_app_generators_approved(request, &approval, &mut observer, &mut Interaction)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Plan changed"));
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|operation| matches!(operation, crate::runtime::HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn app_artifact_plan_scopes_secrets_and_rejects_changed_runtime_state() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            br#"dest = '~/.config/demo'
[artifact]
script = 'build.ts'
teardown = 'unbuild.ts'
runtime = 'bun'
env = [{ source = 'TOKEN', sensitivity = 'secret' }]
[permissions]
schema_version = 1
filesystem = [
  { access = ['execute'], base = 'preset', path = 'build.ts' },
  { access = ['execute'], base = 'preset', path = 'unbuild.ts' },
]
commands = ['bun']
environment = [{ name = 'TOKEN', sensitivity = 'secret' }]
[[files]]
source = 'config.toml'
"#
            .to_vec(),
        )
        .file("app/demo/config.toml", b"config".to_vec())
        .file("app/demo/build.ts", b"process.exit(0)".to_vec())
        .file("app/demo/unbuild.ts", b"process.exit(0)".to_vec())
        .build();
    let mut runtime = runtime(snapshot);
    let optional = runtime
        .plan_app_artifact(AppArtifactPlanRequest {
            category: "demo".to_string(),
            action: AppArtifactAction::Apply,
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(optional.is_ready());
    runtime
        .context_mut_for_test()
        .env
        .insert("TOKEN".to_string(), "top-secret-value".to_string());
    let mut versions = PlanningInputVersions::default();
    versions.insert_secret_version("TOKEN", OpaqueSecretVersion::new("vault-revision-9"));
    let request = AppArtifactPlanRequest {
        category: "demo".to_string(),
        action: AppArtifactAction::Apply,
        input_versions: versions,
    };

    let plan = runtime.plan_app_artifact(request.clone()).await.unwrap();
    assert_eq!(plan.operation, PlanOperationV1::AppArtifactApply);
    assert!(plan.is_ready());
    let encoded = serde_json::to_string(&plan).unwrap();
    assert!(!encoded.contains("http-dir"));
    assert!(!encoded.contains("http/app"));
    assert!(encoded.contains("artifact:cache-dir"));
    assert!(encoded.contains("artifact:state-dir"));
    assert!(!encoded.contains("top-secret-value"));
    assert!(!encoded.contains("vault-revision-9"));
    let remove = runtime
        .plan_app_artifact(AppArtifactPlanRequest {
            action: AppArtifactAction::Remove,
            ..request.clone()
        })
        .await
        .unwrap();
    assert_eq!(remove.operation, PlanOperationV1::AppArtifactRemove);
    assert!(remove.is_ready());
    assert!(!serde_json::to_string(&remove).unwrap().contains("http-dir"));

    // Legacy published files are outside artifact state and must not invalidate approval.
    let legacy = runtime.context().shine_dir.join("http/app/demo/legacy.txt");
    runtime.host().put_file(&legacy, b"retained".to_vec());
    assert_eq!(
        runtime
            .plan_app_artifact(request.clone())
            .await
            .unwrap()
            .fingerprint()
            .unwrap(),
        plan.fingerprint().unwrap()
    );
    assert_eq!(runtime.host().read(&legacy).await.unwrap(), b"retained");

    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime.host().put_file(
        runtime.context().shine_dir.join("state/app/demo/changed"),
        b"changed".to_vec(),
    );
    let mut observer = crate::runtime::NullObserver;
    let error = runtime
        .run_app_artifact_approved(request, &approval, &mut observer)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Plan changed"));
    assert!(
        !runtime
            .host()
            .operations()
            .iter()
            .any(|operation| matches!(operation, crate::runtime::HostOperation::Run { .. }))
    );
}

#[tokio::test]
async fn app_target_plan_ignores_unrelated_manifest_and_live_state() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let demo_destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let other_destination = runtime.context().home_dir.join(".config/other/config.toml");
    runtime
        .host()
        .put_file(&demo_destination, b"desired".to_vec());
    runtime
        .host()
        .put_file(&other_destination, b"first".to_vec());
    let mut manifest = AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![
            copy_entry("app/demo/config.toml", &demo_destination, b"desired"),
            copy_entry("app/other/config.toml", &other_destination, b"first"),
        ],
    };
    put_raw_app_manifest(&runtime, &manifest);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let initial = runtime.plan_apps(request.clone()).await.unwrap();
    // A filtered aggregate still shares the full manifest, including skipped owners.
    let mut batch = app_request(LifecycleOperation::Upgrade, None);
    batch.prune_stale = true;
    let selected = runtime
        .installed_app_upgrade(&batch, ["demo".into()])
        .unwrap();
    let plan = runtime.plan_apps(selected.clone()).await.unwrap();
    assert!(plan.steps.iter().all(|s| s.target != "app/other"));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();

    manifest.entries[1].content_hash = crate::install::hash_content(b"second");
    put_raw_app_manifest(&runtime, &manifest);
    let changed = runtime.plan_apps(selected.clone()).await.unwrap();
    assert!(approval.validate(&changed).is_err());
    // Two unselected owners cannot claim the same backup in a filtered batch.
    let mut sibling = copy_entry(
        "app/third/config.toml",
        &other_destination.with_file_name("third"),
        b"x",
    );
    sibling.backup = Some(other_destination.with_file_name("shared.bak"));
    manifest.entries[1].backup = sibling.backup.clone();
    manifest.entries.push(sibling);
    put_raw_app_manifest(&runtime, &manifest);
    let blocked = runtime.plan_apps(selected).await.unwrap();
    assert_step_diagnostic(&blocked, PlanActionV1::Blocked, "app_backup_occupied");
    runtime
        .host()
        .put_file(&other_destination, b"second".to_vec());
    let unchanged = runtime.plan_apps(request).await.unwrap();
    assert_eq!(initial.inputs.state, unchanged.inputs.state);
    assert_eq!(
        initial.fingerprint().unwrap(),
        unchanged.fingerprint().unwrap()
    );
}

#[tokio::test]
async fn app_upgrade_prune_blocks_stale_copy_with_noncanonical_backup() {
    let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let backup = runtime
        .context()
        .home_dir
        .join(".config/demo/config.legacy");
    runtime.host().put_file(&destination, b"managed".to_vec());
    runtime.host().put_file(&backup, b"original".to_vec());
    let entry = AppEntry {
        backup: Some(backup),
        ..copy_entry("app/demo/config.toml", &destination, b"managed")
    };
    save_app_receipt(&runtime, entry).await;

    let mut batch = app_request(LifecycleOperation::Upgrade, None);
    batch.prune_stale = true;
    let split = runtime
        .installed_app_upgrade(&batch, ["demo".into()])
        .unwrap();
    for request in [batch, split] {
        let plan = runtime.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        assert_step_diagnostic(
            &plan,
            PlanActionV1::Blocked,
            "app_stale_removal_unsupported",
        );
    }
}

#[tokio::test]
async fn split_upgrade_rechecks_retired_source_receipts_and_privileges() {
    let retired = runtime(PresetSnapshot::builder(PresetSourceKind::External).build());
    let mut batch = app_request(LifecycleOperation::Upgrade, None);
    batch.prune_stale = true;
    let split = retired
        .installed_app_upgrade(&batch, ["demo".into()])
        .unwrap();
    assert!(retired.plan_apps(split.clone()).await.is_err());
    seed_privileged_static_copy_app(&retired, b"managed", None).await;
    let plan = retired.plan_apps(split.clone()).await.unwrap();
    assert!(plan.is_ready());
    // Even identical steps must not transfer approval to an unrestricted batch.
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let all = retired.plan_apps(batch.clone()).await.unwrap();
    assert_eq!(plan.steps, all.steps);
    assert!(approval.validate(&all).is_err());
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let active = CoreRuntime::new(
        retired.host().clone(),
        retired.context().clone(),
        privileged_static_copy_app_snapshot(),
    );
    assert!(active.plan_apps(split.clone()).await.is_err());
    let live = active
        .installed_app_upgrade(&batch, ["demo".into()])
        .unwrap();
    assert!(retired.plan_apps(live).await.is_err());

    let empty = CoreRuntime::new(
        retired.host().clone(),
        retired.context().clone(),
        PresetSnapshot::builder(PresetSourceKind::External)
            .file("app/demo/shine.toml", b"dest='~/demo'\nfiles=[]\n".to_vec())
            .build(),
    );
    assert!(empty.plan_apps(split.clone()).await.is_err());
    let scoped = empty
        .installed_app_upgrade(&batch, ["demo".into()])
        .unwrap();
    assert_eq!(empty.plan_apps(scoped).await.unwrap().steps, plan.steps);
    let explicit = app_request(LifecycleOperation::Upgrade, Some("demo"));
    assert!(empty.plan_apps(explicit).await.is_err());

    let mut damaged = app_manifest(&retired).await;
    // Changing just the schema outside the approved batch still invalidates it.
    damaged.schema_version = APP_MANIFEST_SCHEMA_VERSION;
    put_raw_app_manifest(&retired, &damaged);
    let changed = retired.plan_apps(split.clone()).await.unwrap();
    assert_eq!(changed.steps, plan.steps);
    assert!(approval.validate(&changed).is_err());
    damaged.entries[0].source = "app/demo/".into();
    damaged
        .save(retired.host(), &retired.context().shine_dir)
        .await
        .unwrap();
    assert!(retired.plan_apps(split).await.is_err());
}

#[tokio::test]
async fn stale_app_hashing_preserves_destination_admission_and_prune_semantics() {
    for (json, current, released, pruned) in [
        (false, Some("managed"), true, true),
        (false, Some("user edit"), false, false),
        (false, None, false, true),
        (true, Some(r#"{"managed":true,"unowned":42}"#), false, true),
        (true, Some(r#"{"managed":false}"#), false, false),
        (true, Some(r#"{"unowned":42}"#), false, false),
        (true, Some("invalid JSON"), false, false),
        (true, None, false, true),
    ] {
        let runtime = runtime(
            PresetSnapshot::builder(PresetSourceKind::Embedded)
                .file(
                    "app/demo/shine.toml",
                    b"dest = '~/.config/demo'\n[[files]]\nsource = 'new'\ntarget = 'config'\n"
                        .to_vec(),
                )
                .file("app/demo/new", b"replacement".to_vec())
                .build(),
        );
        let destination = runtime.context().home_dir.join(".config/demo/config");
        if let Some(current) = current {
            runtime
                .host()
                .put_file(&destination, current.as_bytes().to_vec());
        }
        let entry = if json {
            json_entry("old", &destination, "managed", br#"{"managed":true}"#)
        } else {
            copy_entry("app/demo/old", &destination, b"managed")
        };
        let manifest = save_app_receipt(&runtime, entry).await;
        let since = runtime.host().operations().len();
        let plan = runtime
            .plan_apps(AppPlanRequest {
                prune_stale: true,
                ..app_request(LifecycleOperation::Upgrade, Some("demo"))
            })
            .await
            .unwrap();
        let new = plan
            .steps
            .iter()
            .find(|step| step.resource.as_deref() == Some("new"))
            .unwrap();
        assert_eq!(
            new.diagnostic_codes
                .iter()
                .any(|code| code == "app_destination_occupied"),
            !released,
            "json={json}, current={current:?}"
        );
        let old = plan
            .steps
            .iter()
            .find(|step| step.resource.as_deref() == Some("old"))
            .unwrap();
        assert_eq!(
            old.action,
            if pruned {
                PlanActionV1::Remove
            } else {
                PlanActionV1::Preserve
            },
            "json={json}, current={current:?}"
        );
        assert_eq!(old.kind, pruned.then_some(PlanStepKindV1::AppStalePrune));
        assert_eq!(
            read_optional(runtime.host(), &destination)
                .await
                .unwrap()
                .as_deref(),
            current.map(str::as_bytes)
        );
        assert_eq!(
            AppManifest::load(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap()
                .entries,
            manifest.entries
        );
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|op| matches!(op, HostOperation::Read(_)))
        );
    }
}

#[tokio::test]
async fn preserved_privileged_app_file_does_not_request_admin() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let (destination, _) = seed_privileged_static_copy_app(&runtime, b"user-modified", None).await;
    let request = app_request(LifecycleOperation::Uninstall, Some("demo"));

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert_step_diagnostic(&plan, PlanActionV1::Preserve, "app_user_modified");
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let mut observer = crate::runtime::NullObserver;
    let report = runtime
        .uninstall_apps_approved(request, &approval, &mut observer, &mut NoAdminInteraction)
        .await
        .unwrap();
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::UserModified
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        b"user-modified"
    );
    let manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_eq!(manifest.entries.len(), 1);
}

#[tokio::test]
async fn forced_app_remove_blocks_an_occupied_transaction_rollback_path() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let (destination, _) = seed_static_copy_app(&runtime, b"user-modified", None).await;
    runtime.host().put_file(
        crate::action::managed_file_rollback_path(&destination),
        b"foreign".to_vec(),
    );

    let plan = runtime
        .plan_apps(AppPlanRequest {
            force: true,
            ..app_request(LifecycleOperation::Uninstall, Some("demo"))
        })
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert_step_diagnostic(&plan, PlanActionV1::Blocked, "app_remove_rollback_occupied");
}

#[tokio::test]
async fn app_managed_remove_blocks_an_occupied_transaction_rollback_path() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let (destination, _) = seed_static_copy_app(&runtime, b"managed", None).await;
    runtime.host().put_file(
        crate::action::managed_file_rollback_path(&destination),
        b"foreign".to_vec(),
    );
    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Uninstall, Some("demo")))
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert_step_diagnostic(&plan, PlanActionV1::Blocked, "app_remove_rollback_occupied");
}
