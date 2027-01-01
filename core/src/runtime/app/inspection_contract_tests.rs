//! Former CLI status scenarios exercised through production inspection and lifecycle projection.
use super::*;
use crate::frontend::{
    AppInspection, FrontendService, InspectionOperationV1, app_update_operation,
};
use crate::runtime::{
    HostOperation, InMemoryHost, InspectionChange, InspectionFileStatus, PresetSnapshot,
    PresetSourceKind, RuntimeContext, RuntimePlatform,
};

fn runtime(destination: &str, files: &str, sources: &[(&str, &[u8])]) -> CoreRuntime<InMemoryHost> {
    let root = std::env::temp_dir().join("shine-app-status-contracts");
    let mut context = RuntimeContext::isolated(
        root.join("home"),
        root.join("state"),
        root.join("presets"),
        root.join("bin"),
        RuntimePlatform::current(),
    );
    context.env.insert("ENABLE".into(), "1".into());
    let metadata = format!(
        "metadata_schema_version = 2\ndest = {destination:?}\n[permissions]\nschema_version = 1\nenvironment = [{{ name = 'ENABLE', sensitivity = 'plain' }}]\n{files}"
    );
    let mut snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/sample/shine.toml", metadata.into_bytes());
    for (name, bytes) in sources {
        snapshot = snapshot.file(format!("app/sample/{name}"), bytes.to_vec());
    }
    CoreRuntime::new(InMemoryHost::new(), context, snapshot.build())
}

fn static_runtime(bytes: &[u8]) -> CoreRuntime<InMemoryHost> {
    runtime(
        "~/dest",
        "[[files]]\nsource = 'dest.txt'\n",
        &[("dest.txt", bytes)],
    )
}

async fn seed(
    runtime: &CoreRuntime<InMemoryHost>,
    resource: &str,
    destination: &Path,
    strategy: AppInstallStrategy,
    hash: u64,
    current: Option<&[u8]>,
) {
    if let Some(bytes) = current {
        runtime.host().put_file(destination, bytes.to_vec());
    }
    AppManifest {
        entries: vec![AppEntry {
            source: format!("app/sample/{resource}"),
            destination: destination.to_path_buf(),
            backup: None,
            content_hash: hash,
            install_strategy: strategy,
            uses_env: false,
            requires_admin: false,
        }],
        ..Default::default()
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
}

async fn seed_copy(
    runtime: &CoreRuntime<InMemoryHost>,
    resource: &str,
    directory: &str,
    recorded: &[u8],
    current: Option<&[u8]>,
) -> PathBuf {
    let destination = runtime.context().home_dir.join(directory).join(resource);
    seed(
        runtime,
        resource,
        &destination,
        AppInstallStrategy::Copy,
        hash_content(recorded),
        current,
    )
    .await;
    destination
}

fn service(runtime: &CoreRuntime<InMemoryHost>) -> FrontendService<InMemoryHost> {
    FrontendService::new(CoreRuntime::new(
        runtime.host().clone(),
        runtime.context().clone(),
        runtime.presets().clone(),
    ))
}

async fn inspect(runtime: &CoreRuntime<InMemoryHost>) -> AppInspection {
    let before = runtime.host().operations().len();
    let result = service(runtime)
        .inspect_apps(vec!["sample".into()])
        .await
        .unwrap();
    assert!(
        runtime.host().operations()[before..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_))),
        "ordinary inspection must only observe"
    );
    assert_eq!(result.files.len(), 1);
    result
}

#[track_caller]
fn dest_file_outcome(inspection: &AppInspection) -> &crate::lifecycle::LifecycleOutcomeV1 {
    assert_eq!(inspection.lifecycle.outcomes.len(), 1);
    let outcome = &inspection.lifecycle.outcomes[0];
    assert_eq!(outcome.target, "app/sample");
    assert_eq!(outcome.resource.as_deref(), Some("dest.txt"));
    // The marker survives JSON escaping of Windows path separators as well.
    assert!(
        !serde_json::to_string(outcome)
            .unwrap()
            .contains("shine-app-status-contracts")
    );
    outcome
}

#[track_caller]
fn assert_update(inspection: &AppInspection, changes: &[InspectionChange]) {
    assert_eq!(
        inspection.files[0].status,
        InspectionFileStatus::UpdateAvail
    );
    assert_eq!(inspection.files[0].changes, changes);
}

#[tokio::test]
async fn secret_inspection_selects_upgrade_without_opening_unowned_content() {
    use crate::runtime::secret_files::{SecretFileObservation, SecretObservation};
    use zeroize::Zeroizing;

    struct NoReceipts(Option<PathBuf>);
    impl SecretFileObservation for NoReceipts {
        fn state(&self, _: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
            Ok(None)
        }
        fn exists(&self, path: &Path) -> Result<bool> {
            Ok(self.0.as_deref() == Some(path))
        }
        fn observe(&self, _: &Path) -> Result<Option<SecretObservation>> {
            panic!("unowned plaintext must not be fingerprinted during inspection")
        }
    }
    let base = static_runtime(b"");
    let home = &base.context().home_dir;
    let workspace = b"version=3\n[env]\ndefault_mode='prod'\n[[file_groups.keys.files]]\nsource='key.enc'\ntarget='key'\n";
    let configured = |auto: bool, present| {
        let metadata = format!(
            "metadata_schema_version=3\ndest='~/dest'\n[[secret_files]]\nworkspace='shine.workspace.toml'\nfile_group='keys'\nmode='prod'\nauto_decrypt={auto}\n"
        );
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/sample/shine.toml", metadata.into_bytes())
            .file("app/sample/shine.workspace.toml", workspace.to_vec())
            .file("app/sample/key.enc", b"cipher".to_vec())
            .build();
        FrontendService::new(
            CoreRuntime::new(base.host().clone(), base.context().clone(), snapshot)
                .with_secret_file_observer(std::sync::Arc::new(NoReceipts(present))),
        )
    };
    let automatic = configured(true, None);
    let before = automatic.inspect_apps(vec![]).await.unwrap();
    assert!(
        before
            .files
            .iter()
            .all(|file| file.status == InspectionFileStatus::NotInstalled)
    );
    assert!(before.lifecycle.outcomes.is_empty());
    seed_copy(
        &base,
        "shine.workspace.toml",
        "dest",
        workspace,
        Some(workspace),
    )
    .await;
    let manual = configured(false, None);
    let manual_file = manual
        .inspect_apps(vec![])
        .await
        .unwrap()
        .files
        .into_iter()
        .find(|file| file.secret.is_some())
        .unwrap();
    assert_eq!(manual_file.status, InspectionFileStatus::UpToDate);
    assert_eq!(app_update_operation(&manual_file), None);
    for existing in [false, true] {
        let automatic = configured(true, existing.then(|| home.join("dest/key")));
        let result = automatic.inspect_apps(vec![]).await.unwrap();
        let secret = result.files.iter().find(|f| f.secret.is_some()).unwrap();
        assert_eq!(
            app_update_operation(secret),
            Some(InspectionOperationV1::Upgrade)
        );
        assert!(secret.desired_content.is_none() && secret.current_content.is_none());
        let outcome = result
            .lifecycle
            .outcomes
            .iter()
            .find(|o| o.resource.as_deref() == Some("secret:key"))
            .unwrap();
        assert_eq!(outcome.status, LifecycleStatus::Pending);
        assert_eq!(outcome.effects.is_empty(), existing);
        assert_eq!(
            outcome.diagnostic_codes,
            [if existing {
                "app_secret_adopt_only_if_equal"
            } else {
                "app_secret_decrypt_create"
            }]
        );
    }
    let automatic = configured(true, Some(home.join("dest/key.shine.secret.rollback")));
    let result = automatic.inspect_apps(vec![]).await.unwrap();
    let file = result.files.iter().find(|f| f.secret.is_some()).unwrap();
    assert_eq!(file.status, InspectionFileStatus::DestinationConflict);
    assert_eq!(app_update_operation(file), None);
    assert!(file.category_install_blocked);
}

#[tokio::test]
async fn app_entry_status_reports_missing_when_destination_absent() {
    let runtime = static_runtime(b"hello");
    seed_copy(&runtime, "dest.txt", "dest", b"hello", None).await;
    let inspection = inspect(&runtime).await;
    assert_eq!(inspection.files[0].status, InspectionFileStatus::Missing);
    assert_eq!(
        app_update_operation(&inspection.files[0]),
        Some(InspectionOperationV1::Upgrade)
    );
    let outcome = dest_file_outcome(&inspection);
    assert_eq!(outcome.status, LifecycleStatus::Pending);
    assert_eq!(
        outcome.effects,
        [
            LifecycleEffect::ResourceWritePreviewed,
            LifecycleEffect::ReceiptWritePreviewed
        ]
    );
    // A formerly elevated file is also ineligible for restoration without its original privilege.
    let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    manifest.entries[0].requires_admin = true;
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let blocked = inspect(&runtime).await;
    assert!(blocked.files[0].category_install_blocked);
    assert!(blocked.report.items[0].operations.is_empty());
    let conflict = dest_file_outcome(&blocked);
    assert!(conflict.effects.is_empty());
    assert_eq!(
        conflict.diagnostic_codes,
        ["app_recreation_privilege_changed"]
    );
}

#[tokio::test]
async fn app_entry_status_reports_user_modified_when_dest_hash_differs() {
    let runtime = static_runtime(b"original");
    seed_copy(
        &runtime,
        "dest.txt",
        "dest",
        b"original",
        Some(b"locally edited"),
    )
    .await;
    let inspection = inspect(&runtime).await;
    assert_eq!(
        inspection.files[0].status,
        InspectionFileStatus::UserModified
    );
    let outcome = dest_file_outcome(&inspection);
    assert_eq!(outcome.status, LifecycleStatus::Conflict);
    assert_eq!(outcome.effects, [LifecycleEffect::UserResourcePreserved]);
    assert_eq!(outcome.diagnostic_codes, ["app_user_modified"]);
}

#[tokio::test]
async fn missing_declared_source_is_rejected_instead_of_being_classified_as_current() {
    // The removed CLI-only helper silently tolerated an unavailable source. The production
    // metadata boundary rejects a missing declared file before inspecting installed bytes.
    let runtime = runtime("~/dest", "[[files]]\nsource = 'missing'\n", &[]);
    seed_copy(&runtime, "missing", "dest", b"hello", Some(b"hello")).await;
    let before = runtime.host().operations().len();
    let error = service(&runtime)
        .inspect_apps(vec!["sample".into()])
        .await
        .err()
        .expect("missing declared source must fail inspection");
    assert_eq!(error.diagnostic().code, "frontend_inspection_app_failed");
    let source = error.into_source();
    assert_eq!(
        source
            .downcast_ref::<crate::runtime::metadata_diagnostic::MetadataDiagnosticError>()
            .unwrap()
            .kind,
        crate::runtime::metadata_diagnostic::MetadataDiagnosticKind::MissingReference
    );
    assert!(runtime.host().operations()[before..].is_empty());
}

#[tokio::test]
async fn app_entry_status_reports_update_available_when_source_changed() {
    let runtime = static_runtime(b"new upstream content");
    seed_copy(&runtime, "dest.txt", "dest", b"hello", Some(b"hello")).await;
    let inspection = inspect(&runtime).await;
    assert_update(&inspection, &[InspectionChange::ContentChanged]);
}

#[tokio::test]
async fn app_file_row_status_reports_not_installed_without_manifest_entry() {
    let runtime = static_runtime(b"source");
    let inspection = inspect(&runtime).await;
    assert_eq!(
        inspection.files[0].destination,
        Some(runtime.context().home_dir.join("dest/dest.txt"))
    );
    assert_eq!(
        inspection.files[0].status,
        InspectionFileStatus::NotInstalled
    );
    assert!(inspection.lifecycle.outcomes.is_empty());
}

#[tokio::test]
async fn app_file_row_status_reports_new_file_in_installed_category_as_update() {
    let runtime = runtime(
        "~/dest",
        "[[files]]\nsource = 'new.txt'\n",
        &[("new.txt", b"new")],
    );
    seed_copy(&runtime, "old.txt", "dest", b"old", Some(b"old")).await;
    let inspection = inspect(&runtime).await;
    assert_update(
        &inspection,
        &[InspectionChange::NewFile {
            destination: runtime.context().home_dir.join("dest/new.txt"),
        }],
    );
}

#[tokio::test]
async fn app_file_row_status_reports_destination_move_as_update() {
    let runtime = static_runtime(b"managed");
    let old = seed_copy(&runtime, "dest.txt", "old", b"managed", Some(b"managed")).await;
    let inspection = inspect(&runtime).await;
    assert_update(
        &inspection,
        &[InspectionChange::DestinationRelocated {
            from: old,
            to: runtime.context().home_dir.join("dest/dest.txt"),
        }],
    );
    let outcome = dest_file_outcome(&inspection);
    assert_eq!(outcome.status, LifecycleStatus::Pending);
    assert_eq!(
        outcome.effects,
        [
            LifecycleEffect::ResourceRemovePreviewed,
            LifecycleEffect::ResourceWritePreviewed,
            LifecycleEffect::ReceiptWritePreviewed
        ]
    );
}

fn manual_runtime() -> CoreRuntime<InMemoryHost> {
    runtime(
        "~/new",
        "[[files]]\nsource = 'dest.txt'\ngenerator = { script = 'generate.sh', env = [{ source = 'ENABLE', sensitivity = 'plain' }], when_env = 'ENABLE', auto = false }\n",
        &[("dest.txt", b"fallback"), ("generate.sh", b"#!/bin/sh\n")],
    )
}

#[tokio::test]
async fn manual_generator_destination_move_preserves_installed_snapshot() {
    let runtime = manual_runtime();
    let old = seed_copy(
        &runtime,
        "dest.txt",
        "old",
        b"generated snapshot",
        Some(b"generated snapshot"),
    )
    .await;
    let inspection = inspect(&runtime).await;
    let file = &inspection.files[0];
    assert_eq!(file.status, InspectionFileStatus::GeneratorNotEvaluated);
    assert_eq!(file.manifest_entry.as_ref().unwrap().destination, old);
    assert_eq!(
        file.current_content.as_deref(),
        Some(b"generated snapshot".as_slice())
    );
    assert!(file.desired_content.is_none());
    assert_eq!(
        file.changes,
        [InspectionChange::DestinationRelocated {
            from: old,
            to: runtime.context().home_dir.join("new/dest.txt"),
        }]
    );
    assert_eq!(app_update_operation(file), None);
}

async fn evaluate_manual(runtime: &CoreRuntime<InMemoryHost>) -> AppInspection {
    runtime
        .host()
        .queue_successful_output(br#"{"managed":2,"other":3}"#);
    service(runtime)
        .inspect_apps_with_options(
            AppInspectionOptions {
                run_generators: true,
                categories: vec!["sample".into()],
            },
            &mut crate::runtime::NullObserver,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn explicit_manual_evaluation_requires_a_matching_receipt_for_refresh() {
    for (source, operation, diagnostic) in [
        (
            "dest.txt",
            InspectionOperationV1::Refresh,
            "app_manual_refresh_required",
        ),
        (
            "other.txt",
            InspectionOperationV1::Install,
            "app_manual_install_required",
        ),
    ] {
        let runtime = manual_runtime();
        seed_copy(&runtime, source, "new", b"previous", Some(b"previous")).await;
        let result = evaluate_manual(&runtime).await;
        assert_eq!(app_update_operation(&result.files[0]), Some(operation));
        assert_eq!(result.report.items[0].operations, [operation]);
        assert_eq!(dest_file_outcome(&result).diagnostic_codes, [diagnostic]);
    }
}

#[tokio::test]
async fn manual_install_advice_accounts_for_the_whole_category() {
    let runtime = runtime(
        "~/new",
        r#"[[files]]
source = 'dest.txt'
generator = { script = 'gen.sh', when_env = 'ENABLE', env = [{ source = 'ENABLE', sensitivity = 'plain' }], auto = false }
[[files]]
source = 'installed.txt'
generator = { script = 'gen.sh', when_env = 'OLD_TRIGGER', env = [{ source = 'OLD_TRIGGER', sensitivity = 'secret' }], auto = false }"#,
        &[
            ("dest.txt", b"new"),
            ("installed.txt", b"fallback"),
            ("gen.sh", b"echo next"),
        ],
    );
    seed_copy(&runtime, "installed.txt", "new", b"old", Some(b"old")).await;
    let result = evaluate_manual(&runtime).await;
    assert!(result.report.items.iter().all(|i| i.operations.is_empty()));
    let added = result
        .lifecycle
        .outcomes
        .iter()
        .find(|o| o.resource.as_deref() == Some("dest.txt"))
        .unwrap();
    assert_eq!(
        added.diagnostic_codes,
        ["app_install_generator_input_required"]
    );
    assert!(added.effects.is_empty());
    assert!(
        !serde_json::to_string(&result.report)
            .unwrap()
            .contains("OLD_TRIGGER")
    );
}

fn manual_json_runtime(strategy: &str) -> CoreRuntime<InMemoryHost> {
    runtime(
        "~/new",
        &format!(
            "[[files]]\nsource='dest.txt'\n{strategy}\ngenerator = {{ script = 'gen.sh', when_env = 'ENABLE', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], auto = false }}\n"
        ),
        &[("dest.txt", b"{}"), ("gen.sh", b"echo next")],
    )
}

#[tokio::test]
async fn manual_refresh_respects_strategy_conflicts_before_json_review() {
    let merge = "install_mode='json-merge'\nmanaged_keys=['managed','other']";
    let recorded = AppInstallStrategy::JsonMerge {
        managed_keys: vec!["managed".into()],
        personal_keys: Default::default(),
    };
    for (desired, previous, code) in [
        (
            merge,
            AppInstallStrategy::Copy,
            "app_strategy_backup_requires_restore",
        ),
        ("", recorded.clone(), "app_strategy_unowned_json"),
        (merge, recorded, "app_strategy_json_key_occupied"),
    ] {
        let runtime = manual_json_runtime(desired);
        let dest = runtime.context().home_dir.join("new/dest.txt");
        let bytes = br#"{"managed":1,"other":99}"#;
        let hash = installed_strategy_hash(&previous, bytes).unwrap().unwrap();
        let backup = previous.is_copy();
        seed(&runtime, "dest.txt", &dest, previous, hash, Some(bytes)).await;
        if backup {
            let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap();
            manifest.entries[0].backup = Some(dest.with_extension("bak"));
            manifest
                .save(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap();
        }
        let result = evaluate_manual(&runtime).await;
        assert!(result.report.items[0].operations.is_empty());
        let outcome = dest_file_outcome(&result);
        assert_eq!(outcome.diagnostic_codes, [code]);
        assert!(outcome.effects.is_empty());
    }
}

#[tokio::test]
async fn manual_personal_only_json_has_no_content_to_refresh_or_move() {
    let merge = "install_mode='json-merge'\nmanaged_keys=['other']";
    for (directory, manual) in [("new", true), ("old", true), ("old", false)] {
        let mut runtime = if manual {
            manual_json_runtime(merge)
        } else {
            runtime(
                "~/new",
                &format!("[[files]]\nsource='dest.txt'\n{merge}"),
                &[("dest.txt", b"{}")],
            )
        };
        runtime.context_mut_for_test().env.clear();
        let dest = runtime.context().home_dir.join(directory).join("dest.txt");
        seed(
            &runtime,
            "dest.txt",
            &dest,
            AppInstallStrategy::JsonMerge {
                managed_keys: Vec::new(),
                personal_keys: BTreeSet::from(["other".into()]),
            },
            hash_content(b"{}"),
            None,
        )
        .await;
        for result in [inspect(&runtime).await, evaluate_manual(&runtime).await] {
            let file = &result.files[0];
            assert_eq!(
                file.assessment_diagnostic,
                Some(if manual {
                    "app_personal_keys_only"
                } else {
                    "app_personal_receipt_relocation"
                })
            );
            let outcome = dest_file_outcome(&result);
            if directory == "old" {
                assert_eq!(
                    result.report.items[0].operations,
                    [InspectionOperationV1::Upgrade]
                );
                assert_eq!(outcome.effects, [LifecycleEffect::ReceiptWritePreviewed]);
            } else {
                assert!(!file.category_install_blocked);
                assert_eq!(file.status, InspectionFileStatus::UpToDate);
                assert!(outcome.effects.is_empty());
            }
        }
    }
}

#[tokio::test]
async fn narrowing_json_keys_previews_a_write_only_if_values_change() {
    let current = br#"{"managed":1,"retired":2}"#;
    let keys = vec!["managed".into(), "retired".into()];
    for (value, write) in [(1, false), (3, true)] {
        let rt = runtime(
            "~/dest",
            "[[files]]\nsource='dest.txt'\ninstall_mode='json-merge'\nmanaged_keys=['managed']\n",
            &[("dest.txt", format!(r#"{{"managed":{value}}}"#).as_bytes())],
        );
        seed(
            &rt,
            "dest.txt",
            &rt.context().home_dir.join("dest/dest.txt"),
            AppInstallStrategy::JsonMerge {
                managed_keys: keys.clone(),
                personal_keys: Default::default(),
            },
            crate::runtime::managed_json::managed_json_hash(current, &keys).unwrap(),
            Some(current),
        )
        .await;
        let inspection = inspect(&rt).await;
        let effects = &dest_file_outcome(&inspection).effects;
        assert_eq!(
            effects.contains(&LifecycleEffect::ResourceWritePreviewed),
            write
        );
        assert!(effects.contains(&LifecycleEffect::ReceiptWritePreviewed));
    }
}

#[tokio::test]
async fn missing_json_retirement_previews_only_the_receipt_even_with_an_enabled_generator() {
    for auto in [true, false] {
        let rt = runtime(
            "~/new",
            &format!(
                "[[files]]\nsource='dest.txt'\ninstall_mode='json-merge'\nmanaged_keys=['other']\ngenerator={{script='gen.sh',when_env='ENABLE',auto={auto},env=[{{source='ENABLE',sensitivity='plain'}}]}}"
            ),
            &[("dest.txt", b"{}"), ("gen.sh", b"exit 1")],
        );
        seed(
            &rt,
            "dest.txt",
            &rt.context().home_dir.join("new/dest.txt"),
            AppInstallStrategy::JsonMerge {
                managed_keys: vec!["managed".into()],
                personal_keys: BTreeSet::from(["other".into()]),
            },
            hash_content(b"{}"),
            None,
        )
        .await;
        for result in [inspect(&rt).await, evaluate_manual(&rt).await] {
            assert!(result.files[0].category_install_blocked);
            assert!(result.files[0].manual.is_none());
            assert_eq!(
                result.report.items[0].operations,
                [InspectionOperationV1::Upgrade]
            );
            assert_eq!(
                dest_file_outcome(&result).effects,
                [LifecycleEffect::ReceiptWritePreviewed]
            );
        }
        assert!(rt.host().process_requests().is_empty());
    }
}

#[tokio::test]
async fn explicit_manual_evaluation_selects_enabled_fallback_without_exposing_inputs() {
    let mut runtime = runtime(
        "~/new",
        r#"[[files]]
source = 'dest.txt'
[files.generator]
script = 'primary.sh'
when_env = 'PRIMARY'
env = [{ source = 'PRIMARY', sensitivity = 'secret' }]
auto = false
[files.generator.fallback]
script = 'fallback.sh'
when_env = 'ENABLE'
env = [{ source = 'ENABLE', sensitivity = 'plain' }]
auto = false"#,
        &[
            ("dest.txt", b"placeholder"),
            ("primary.sh", b"exit 1"),
            ("fallback.sh", b"echo next"),
        ],
    );
    runtime
        .context_mut_for_test()
        .env
        .insert("ENABLE".into(), "private-input".into());
    seed_copy(&runtime, "dest.txt", "new", b"previous", Some(b"previous")).await;
    let result = evaluate_manual(&runtime).await;
    let file = &result.files[0];
    assert_eq!(
        file.code_analysis.as_ref().unwrap().script.as_deref(),
        Some("fallback.sh")
    );
    assert_eq!(
        app_update_operation(file),
        Some(InspectionOperationV1::Refresh)
    );
    assert!(
        !serde_json::to_string(&result.report)
            .unwrap()
            .contains("private-input")
    );
    assert!(
        !serde_json::to_string(&result.lifecycle)
            .unwrap()
            .contains("private-input")
    );
    // A present primary key still wins selection. Its blank value blocks refresh.
    runtime
        .context_mut_for_test()
        .env
        .insert("PRIMARY".into(), "  ".into());
    let before = runtime.host().operations().len();
    let blocked = evaluate_manual(&runtime).await;
    assert_eq!(
        blocked.files[0].status,
        InspectionFileStatus::GeneratorNotEvaluated
    );
    assert!(blocked.report.items[0].operations.is_empty());
    assert!(
        runtime.host().operations()[before..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
}

#[tokio::test]
async fn explicit_manual_evaluation_preserves_modification_and_conflict_priority() {
    let runtime = manual_runtime();
    seed_copy(&runtime, "dest.txt", "old", b"previous", Some(b"edited")).await;
    let modified = evaluate_manual(&runtime).await;
    assert_eq!(modified.files[0].status, InspectionFileStatus::UserModified);
    assert!(modified.report.items[0].operations.is_empty());
    runtime.host().put_file(
        runtime.context().home_dir.join("new/dest.txt"),
        b"occupied".to_vec(),
    );
    let conflict = evaluate_manual(&runtime).await;
    assert_eq!(
        conflict.files[0].status,
        InspectionFileStatus::DestinationConflict
    );
    assert!(conflict.report.items[0].operations.is_empty());
}

#[tokio::test]
async fn explicit_manual_evaluation_without_trigger_never_compares_static_bytes() {
    for (input, bytes) in [
        (None, b"previous".as_slice()),
        (None, b"fallback"),
        (Some(""), b"previous"),
        (Some(" \t "), b"previous"),
    ] {
        let mut runtime = manual_runtime();
        runtime.context_mut_for_test().env.clear();
        if let Some(value) = input {
            runtime
                .context_mut_for_test()
                .env
                .insert("ENABLE".into(), value.into());
        }
        seed_copy(&runtime, "dest.txt", "new", bytes, Some(bytes)).await;
        let before = runtime.host().operations().len();
        let result = evaluate_manual(&runtime).await;
        let file = &result.files[0];
        assert_eq!(file.status, InspectionFileStatus::GeneratorNotEvaluated);
        assert_eq!(
            file.assessment_diagnostic,
            Some("app_generator_trigger_missing")
        );
        assert!(file.desired_content.is_none() && file.changes.is_empty());
        assert!(file.code_analysis.is_none());
        assert!(result.report.items[0].operations.is_empty());
        assert_eq!(
            dest_file_outcome(&result).diagnostic_codes,
            ["app_generator_trigger_missing"]
        );
        assert!(dest_file_outcome(&result).effects.is_empty());
        assert!(
            runtime.host().operations()[before..]
                .iter()
                .all(|op| matches!(op, HostOperation::Read(_)))
        );
    }
}

#[tokio::test]
async fn explicit_manual_evaluation_reports_relocation_without_refresh_or_writes() {
    use crate::runtime::FileSystemObservationHost;
    let runtime = manual_runtime();
    let old = seed_copy(&runtime, "dest.txt", "old", b"previous", Some(b"previous")).await;
    let receipt_path = runtime.context().shine_dir.join("app-manifest.toml");
    let receipt = runtime.host().read(&receipt_path).await.unwrap();
    let before = runtime.host().operations().len();
    let result = evaluate_manual(&runtime).await;
    let new = runtime.context().home_dir.join("new/dest.txt");
    assert_update(
        &result,
        &[
            InspectionChange::DestinationRelocated {
                from: old.clone(),
                to: new.clone(),
            },
            InspectionChange::ContentChanged,
        ],
    );
    assert!(result.report.items[0].operations.is_empty());
    assert!(dest_file_outcome(&result).effects.is_empty());
    assert_eq!(app_update_operation(&result.files[0]), None);
    assert_eq!(
        result.lifecycle.outcomes[0].diagnostic_codes,
        ["app_manual_destination_changed"]
    );
    assert_eq!(runtime.host().read(&old).await.unwrap(), b"previous");
    assert_eq!(runtime.host().read(&receipt_path).await.unwrap(), receipt);
    assert!(runtime.host().read(&new).await.unwrap_err().is_not_found());
    let protected = [&old, &new, &receipt_path];
    assert!(!runtime.host().operations()[before..].iter().any(|op| {
        matches!(op, HostOperation::Write(path) | HostOperation::Remove(path) if protected.contains(&path))
    }));
}

#[tokio::test]
async fn app_destination_move_can_also_report_content_change() {
    let runtime = static_runtime(b"new content");
    let old = seed_copy(
        &runtime,
        "dest.txt",
        "old",
        b"old content",
        Some(b"old content"),
    )
    .await;
    let inspection = inspect(&runtime).await;
    assert_update(
        &inspection,
        &[
            InspectionChange::DestinationRelocated {
                from: old,
                to: runtime.context().home_dir.join("dest/dest.txt"),
            },
            InspectionChange::ContentChanged,
        ],
    );
}

#[tokio::test]
async fn inspection_uses_the_recorded_strategy_to_detect_local_changes() {
    let runtime = runtime(
        "~/dest",
        "[[files]]\nsource='settings.json'\ninstall_mode='json-merge'\nmanaged_keys=['managed']\n",
        &[("settings.json", br#"{"managed":2}"#)],
    );
    let old = br#"{"managed":1,"user":true}"#;
    let dest = seed_copy(&runtime, "settings.json", "dest", old, Some(old)).await;
    assert_update(
        &inspect(&runtime).await,
        &[
            InspectionChange::DeploymentChanged {
                field: "install strategy",
                from: "copy".into(),
                to: "json-merge (managed)".into(),
            },
            InspectionChange::ContentChanged,
        ],
    );
    runtime
        .host()
        .put_file(&dest, br#"{"managed":1,"user":false}"#.to_vec());
    assert_eq!(
        inspect(&runtime).await.files[0].status,
        InspectionFileStatus::UserModified
    );
}

#[tokio::test]
async fn json_inspection_tracks_managed_keys_without_claiming_unrelated_values() {
    use crate::runtime::managed_json::managed_json_hash;
    let desired = br#"{"managed":1}"#;
    for (current, status) in [
        (
            br#"{"managed":1,"user":"keep"}"#.as_slice(),
            InspectionFileStatus::UpToDate,
        ),
        (
            br#"{"managed":2,"user":"keep"}"#.as_slice(),
            InspectionFileStatus::UserModified,
        ),
        (
            br#"{"user":"keep"}"#.as_slice(),
            InspectionFileStatus::Partial,
        ),
    ] {
        let runtime = runtime(
            "~/dest",
            "[[files]]\nsource = 'settings.json'\ninstall_mode = 'json-merge'\nmanaged_keys = ['managed']\n",
            &[("settings.json", desired)],
        );
        let destination = runtime.context().home_dir.join("dest/settings.json");
        let keys = vec!["managed".into()];
        seed(
            &runtime,
            "settings.json",
            &destination,
            AppInstallStrategy::JsonMerge {
                managed_keys: keys.clone(),
                personal_keys: Default::default(),
            },
            managed_json_hash(desired, &keys).unwrap(),
            Some(current),
        )
        .await;
        let inspection = inspect(&runtime).await;
        assert_eq!(inspection.files[0].status, status);
        assert_eq!(
            app_update_operation(&inspection.files[0]),
            (status == InspectionFileStatus::Partial).then_some(InspectionOperationV1::Upgrade)
        );
        if status == InspectionFileStatus::Partial {
            assert_eq!(
                inspection
                    .lifecycle
                    .outcomes
                    .iter()
                    .find(|r| r.resource.as_deref() == Some("settings.json"))
                    .unwrap()
                    .status,
                LifecycleStatus::Pending
            );
        }
        assert_eq!(
            inspection.files[0].current_content.as_deref(),
            Some(current)
        );
        if status == InspectionFileStatus::Partial {
            runtime.host().put_file(&destination, b"bad JSON".to_vec());
            let err = runtime.inspect_apps_read_only(&[]).await.unwrap_err();
            let detail = format!("{err:#}");
            assert!(
                detail.contains("destination must be a JSON object")
                    && !detail.contains("app recover"),
                "{detail}"
            );
        }
    }
}
