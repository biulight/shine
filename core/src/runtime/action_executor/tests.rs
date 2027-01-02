use super::*;
use crate::action::{
    DeclarativeActionV1, ForcedManagedFileBackupV1, ForcedManagedFileRemoveSpecV1,
    ManagedFileCreationWithBackupSpecV1, ManagedFileRemoveSpecV1,
    ManagedFileRemoveWithBackupSpecV1, ManagedFileUpdateSpecV1, ManagedJsonMergeSpecV1,
    ManagedJsonRemoveSpecV1,
};
use crate::install::AppEntry;
use crate::plan::PlanStepV1;
use crate::runtime::{
    HostOperation, InMemoryHost, PresetSnapshot, PresetSourceKind, RuntimePlatform,
};
use std::path::PathBuf;

mod recovery_observations;

fn runtime() -> CoreRuntime<InMemoryHost> {
    let home = PathBuf::from("/home/test");
    let shine = home.join(".shine");
    let context = super::super::RuntimeContext::isolated(
        home,
        shine.clone(),
        shine.join("presets"),
        shine.join("bin"),
        RuntimePlatform::Linux,
    );
    CoreRuntime::new(
        InMemoryHost::new(),
        context,
        PresetSnapshot::builder(PresetSourceKind::External).build(),
    )
}

async fn read_journal(
    runtime: &CoreRuntime<InMemoryHost>,
) -> Result<Vec<u8>, crate::runtime::HostError> {
    runtime
        .host()
        .read(&runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE))
        .await
}

fn action_ir(runtime: &CoreRuntime<InMemoryHost>, content: &[u8]) -> ActionIrV1 {
    ActionIrV1::new(
        "operation-1",
        vec![DeclarativeActionV1::create_managed_file(
            "action-1",
            "app/demo",
            "config",
            runtime.context().home_dir.join(".config/demo/config"),
            hash_content(content),
            false,
        )],
    )
}

fn update_action_ir(
    runtime: &CoreRuntime<InMemoryHost>,
    original: &[u8],
    content: &[u8],
) -> ActionIrV1 {
    ActionIrV1::new(
        "operation-update",
        vec![DeclarativeActionV1::update_managed_file(
            "action-update",
            "app/demo",
            "config",
            ManagedFileUpdateSpecV1 {
                destination: runtime.context().home_dir.join(".config/demo/config"),
                previous_backup: None,
                original_mode: Some(0o100644),
                original_hash: hash_content(original),
                desired_hash: hash_content(content),
                requires_admin: false,
            },
        )],
    )
}

fn remove_action_ir(runtime: &CoreRuntime<InMemoryHost>, original: &[u8]) -> ActionIrV1 {
    ActionIrV1::new(
        "operation-remove",
        vec![DeclarativeActionV1::remove_managed_file(
            "action-remove",
            "app/demo",
            "config",
            ManagedFileRemoveSpecV1 {
                destination: runtime.context().home_dir.join(".config/demo/config"),
                original_mode: Some(0o100644),
                original_hash: hash_content(original),
                uses_env: false,
                requires_admin: false,
            },
        )],
    )
}

fn backup_remove_action_ir(
    runtime: &CoreRuntime<InMemoryHost>,
    managed: &[u8],
    original: &[u8],
) -> ActionIrV1 {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    ActionIrV1::new(
        "operation-remove-with-backup",
        vec![DeclarativeActionV1::remove_managed_file_with_backup(
            "action-remove-with-backup",
            "app/demo",
            "config",
            ManagedFileRemoveWithBackupSpecV1 {
                destination: destination.clone(),
                backup: crate::install::backup_path(&destination),
                managed_mode: Some(0o100644),
                managed_hash: hash_content(managed),
                backup_mode: Some(0o100644),
                backup_hash: hash_content(original),
                uses_env: false,
                requires_admin: false,
            },
        )],
    )
}

fn forced_remove_action_ir(
    runtime: &CoreRuntime<InMemoryHost>,
    managed: &[u8],
    current: &[u8],
    original: Option<&[u8]>,
) -> ActionIrV1 {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let persistent_backup = original.map(|content| ForcedManagedFileBackupV1 {
        path: crate::install::backup_path(&destination),
        mode: Some(0o100644),
        hash: hash_content(content),
    });
    ActionIrV1::new(
        "operation-forced-remove",
        vec![DeclarativeActionV1::force_remove_managed_file(
            "action-forced-remove",
            "app/demo",
            "config",
            ForcedManagedFileRemoveSpecV1 {
                destination,
                persistent_backup,
                receipt_hash: hash_content(managed),
                current_mode: Some(0o100644),
                current_hash: hash_content(current),
                uses_env: false,
                requires_admin: false,
            },
        )],
    )
}

fn json_keys() -> Vec<String> {
    vec!["proxy".to_string(), "containersProxy".to_string()]
}

fn json_merge_action_ir(
    runtime: &CoreRuntime<InMemoryHost>,
    original: Option<&[u8]>,
    previous_receipt_hash: Option<u64>,
    source: &[u8],
) -> ActionIrV1 {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    ActionIrV1::new(
        "operation-json-merge",
        vec![DeclarativeActionV1::merge_managed_json(
            "action-json-merge",
            "app/demo",
            "config",
            ManagedJsonMergeSpecV1 {
                personal_keys: Default::default(),
                previous_strategy: None,
                destination,
                original_mode: original.map(|_| 0o100644),
                original_hash: original.map(hash_content),
                previous_receipt_hash,
                desired_managed_hash: managed_json_hash(source, &json_keys()).unwrap(),
                managed_keys: json_keys(),
            },
        )],
    )
}

fn json_remove_action_ir(
    runtime: &CoreRuntime<InMemoryHost>,
    receipt_source: &[u8],
    current: &[u8],
) -> ActionIrV1 {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    ActionIrV1::new(
        "operation-json-remove",
        vec![DeclarativeActionV1::remove_managed_json(
            "action-json-remove",
            "app/demo",
            "config",
            ManagedJsonRemoveSpecV1 {
                personal_keys: Default::default(),
                destination,
                original_mode: Some(0o100644),
                original_hash: hash_content(current),
                receipt_managed_hash: managed_json_hash(receipt_source, &json_keys()).unwrap(),
                current_managed_hash: installed_json_hash(current, &json_keys()).unwrap().unwrap(),
                managed_keys: json_keys(),
                uses_env: false,
            },
        )],
    )
}

fn privileged_removal_ir(mut ir: ActionIrV1) -> ActionIrV1 {
    for action in &mut ir.actions {
        match &mut action.kind {
            ActionKindV1::RemoveManagedFile { requires_admin, .. }
            | ActionKindV1::RemoveManagedFileWithBackup { requires_admin, .. }
            | ActionKindV1::ForceRemoveManagedFile { requires_admin, .. } => {
                *requires_admin = true;
            }
            _ => panic!("expected a managed-file removal action"),
        }
    }
    ir
}

fn privileged_managed_file_ir(mut ir: ActionIrV1) -> ActionIrV1 {
    for action in &mut ir.actions {
        match &mut action.kind {
            ActionKindV1::CreateManagedFile { requires_admin, .. }
            | ActionKindV1::CreateManagedFileWithBackup { requires_admin, .. }
            | ActionKindV1::UpdateManagedFile { requires_admin, .. } => {
                *requires_admin = true;
            }
            _ => panic!("expected a managed-file create or update action"),
        }
    }
    ir
}

fn approved_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: &ActionIrV1,
    operation: PlanOperationV1,
    state_label: &str,
    step: PlanStepV1,
) -> (PlanV1, PlanApprovalV1) {
    let required = ir
        .permission_requirements(|path| review_path(runtime.context(), path))
        .required;
    let plan = PlanV1::new(
        operation,
        PlanInputsV1 {
            preset: runtime.presets().lifecycle_digest_v1().unwrap(),
            state: SnapshotDigestV1::builder(state_label).finish(),
        },
        vec![step],
        required.clone(),
        &required,
        std::iter::empty::<String>(),
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    (plan, approval)
}

fn approved_install_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: &ActionIrV1,
) -> (PlanV1, PlanApprovalV1) {
    approved_plan(
        runtime,
        ir,
        PlanOperationV1::Install,
        "test-state",
        PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Create),
    )
}

fn approved_update_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: &ActionIrV1,
) -> (PlanV1, PlanApprovalV1) {
    approved_plan(
        runtime,
        ir,
        PlanOperationV1::Upgrade,
        "test-update-state",
        PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Update),
    )
}

fn approved_remove_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: &ActionIrV1,
) -> (PlanV1, PlanApprovalV1) {
    approved_plan(
        runtime,
        ir,
        PlanOperationV1::Uninstall,
        "test-remove-state",
        PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Remove),
    )
}

fn approved_forced_remove_plan(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: &ActionIrV1,
) -> (PlanV1, PlanApprovalV1) {
    approved_plan(
        runtime,
        ir,
        PlanOperationV1::Uninstall,
        "test-forced-remove-state",
        PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Remove)
            .with_kind(PlanStepKindV1::AppForcedRemoval)
            .with_diagnostic_code("app_user_modification_override"),
    )
}

#[track_caller]
fn assert_recovery_step(plan: &PlanV1, action: PlanActionV1, code: &str) {
    assert!(
        plan.steps.iter().any(|step| step.action == action
            && step.diagnostic_codes.iter().any(|actual| actual == code)),
        "missing {action:?} step with diagnostic {code}"
    );
}

async fn approve_and_recover(
    runtime: &CoreRuntime<InMemoryHost>,
    plan: &PlanV1,
) -> AppRecoveryReportV1 {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap()
}

fn fail_journal_write_after(runtime: &CoreRuntime<InMemoryHost>, successful_writes: usize) {
    runtime.host().fail_write_after(
        runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE),
        successful_writes,
    );
}

async fn mark_receipt_committed(runtime: &CoreRuntime<InMemoryHost>, action_id: &str) {
    let state_dir = &runtime.context().shine_dir;
    let (mut journal, _) = load_app_operation_journal(runtime.host(), state_dir)
        .await
        .unwrap()
        .unwrap();
    journal.mark_receipt_committed(action_id).unwrap();
    save_app_operation_journal(runtime.host(), state_dir, &journal)
        .await
        .unwrap();
}

async fn seed_receipted_file(
    runtime: &CoreRuntime<InMemoryHost>,
    on_disk: &[u8],
    receipted: &[u8],
) -> (PathBuf, PathBuf) {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, on_disk.to_vec());
    save_matching_receipt(runtime, receipted).await;
    (destination, rollback)
}

async fn seed_receipted_file_with_backup(
    runtime: &CoreRuntime<InMemoryHost>,
    on_disk: &[u8],
    receipted: &[u8],
    original: &[u8],
) -> (PathBuf, PathBuf, PathBuf) {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let backup = crate::install::backup_path(&destination);
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, on_disk.to_vec());
    runtime.host().put_file(&backup, original.to_vec());
    save_matching_receipt_with_backup(runtime, receipted, Some(backup.clone())).await;
    (destination, backup, rollback)
}

async fn save_matching_receipt(runtime: &CoreRuntime<InMemoryHost>, content: &[u8]) {
    save_matching_receipt_with_backup(runtime, content, None).await;
}

#[test]
fn removal_authority_uses_typed_intent_instead_of_diagnostic_codes() {
    let runtime = runtime();
    let ir = remove_action_ir(&runtime, b"managed");
    let action = &ir.actions[0];
    let (mut plan, _) = approved_forced_remove_plan(&runtime, &ir);
    plan.steps[0].diagnostic_codes.clear();
    assert!(app_removal_plan_authorizes(&plan, action, true));
    plan.steps[0].kind = None;
    plan.steps[0]
        .diagnostic_codes
        .push("app_user_modification_override".into());
    assert!(!app_removal_plan_authorizes(&plan, action, true));

    plan.operation = PlanOperationV1::Upgrade;
    plan.steps[0].diagnostic_codes = vec!["app_stale_source_pruned".into()];
    assert!(!app_removal_plan_authorizes(&plan, action, false));
    plan.steps[0].kind = Some(PlanStepKindV1::AppStalePrune);
    plan.steps[0].diagnostic_codes.clear();
    assert!(app_removal_plan_authorizes(&plan, action, false));
    assert!(!app_removal_plan_authorizes(&plan, action, true));
}

#[tokio::test]
async fn missing_copy_recreation_needs_distinct_receipts_and_explicit_app_intent() {
    let rt = runtime();
    let mut ir = action_ir(&rt, b"new");
    let recreate = |previous_hash, previous_backup| RollbackSupportV1::RemoveRecreatedIfUnchanged {
        previous_hash,
        previous_backup,
        previous_uses_env: false,
    };
    ir.actions[0].rollback = recreate(hash_content(b"new"), None);
    assert!(ir.validate().is_err());
    ir.actions[0].rollback = recreate(
        hash_content(b"old"),
        Some(rt.context().home_dir.join("other")),
    );
    assert!(ir.validate().is_err());
    ir.actions[0].rollback = recreate(hash_content(b"old"), None);
    ir.actions[0].target = "sys/demo".into();
    assert!(ir.validate().is_err());
    ir.actions[0].target = "app/demo".into();
    ir.validate().unwrap();
    save_matching_receipt(&rt, b"old").await;
    let (mut plan, approval) = approved_update_plan(&rt, &ir);
    let run = async |plan: &PlanV1, approval: &PlanApprovalV1| {
        rt.execute_app_managed_file_creation_approved(plan, approval, ir.clone(), b"new")
            .await
            .unwrap_err()
            .to_string()
    };
    assert!(run(&plan, &approval).await.contains("not described"));
    plan.steps[0].kind = Some(PlanStepKindV1::AppFileRecreation);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let path = rt.context().home_dir.join(".config/demo/config");
    rt.host().put_file(&path, b"late edit".to_vec());
    assert!(run(&plan, &approval).await.contains("absent destination"));
    assert_eq!(rt.host().read(&path).await.unwrap(), b"late edit");
    assert!(read_journal(&rt).await.unwrap_err().is_not_found());
}

async fn save_matching_receipt_with_backup(
    runtime: &CoreRuntime<InMemoryHost>,
    content: &[u8],
    backup: Option<PathBuf>,
) {
    AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![AppEntry {
            source: "app/demo/config".to_string(),
            destination: runtime.context().home_dir.join(".config/demo/config"),
            backup,
            content_hash: hash_content(content),
            install_strategy: AppInstallStrategy::Copy,
            uses_env: false,
            requires_admin: false,
        }],
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
}

async fn save_matching_privileged_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    content: &[u8],
    backup: Option<PathBuf>,
) {
    AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![AppEntry {
            source: "app/demo/config".to_string(),
            destination: runtime.context().home_dir.join(".config/demo/config"),
            backup,
            content_hash: hash_content(content),
            install_strategy: AppInstallStrategy::Copy,
            uses_env: false,
            requires_admin: true,
        }],
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
}

async fn save_json_receipt(runtime: &CoreRuntime<InMemoryHost>, source: &[u8]) {
    AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![AppEntry {
            source: "app/demo/config".to_string(),
            destination: runtime.context().home_dir.join(".config/demo/config"),
            backup: None,
            content_hash: managed_json_hash(source, &json_keys()).unwrap(),
            install_strategy: AppInstallStrategy::JsonMerge {
                managed_keys: json_keys(),
                personal_keys: Default::default(),
            },
            uses_env: false,
            requires_admin: false,
        }],
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
}

async fn remove_matching_receipt(runtime: &CoreRuntime<InMemoryHost>) {
    AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: Vec::new(),
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
}

#[tokio::test]
async fn managed_file_creation_stays_journaled_until_receipt_commit() {
    let inputs = crate::runtime::tests::ChangingInputs::default();
    let runtime = runtime().with_configuration_check(Box::new(inputs.clone()));
    let host = runtime.host();
    let state = &runtime.context().shine_dir;
    let manifest = state.join("app-manifest.toml");
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    let action = ir.actions[0].clone();
    let execution = runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await
        .unwrap();
    let evidence = read_journal(&runtime).await.unwrap();
    assert!(
        !std::str::from_utf8(&evidence)
            .unwrap()
            .contains("managed-content")
    );
    let error = runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("matching manifest receipt"));
    assert_eq!(read_journal(&runtime).await.unwrap(), evidence);
    let mirror = state.join("overlay");
    let directory = runtime.context().home_dir.join(".config/demo");
    host.symlink(&directory, &mirror).await.unwrap();
    assert!(
        runtime
            .persist_app_operation(&AppManifest::default(), &execution)
            .await
            .is_err()
    );
    assert!(host.read(&manifest).await.unwrap_err().is_not_found());
    assert_eq!(read_journal(&runtime).await.unwrap(), evidence);
    host.remove_file(&mirror).await.unwrap();
    let damaged = b"PRIVATE_CANARY = [bad]";
    host.put_file(&manifest, damaged.to_vec());
    for error in [
        load_app_manifest_for_action(host, state, &action)
            .await
            .unwrap_err(),
        runtime
            .commit_app_managed_file_operation(&execution)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(
            format!("{error:#}"),
            "failed to parse app manifest (contents omitted)"
        );
    }
    assert_eq!(host.read(&manifest).await.unwrap(), damaged);
    assert_eq!(read_journal(&runtime).await.unwrap(), evidence);
    // Reacquiring the operation lock to finish the existing journal must still
    // succeed after the original inputs stop authorizing new actions.
    assert!(execution.privileged_operation.is_none());
    inputs.invalidate();
    assert!(runtime.verify_configuration().await.is_err());
    save_matching_receipt(&runtime, content).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert!(read_journal(&runtime).await.unwrap_err().is_not_found());
    assert_eq!(host.read(&directory.join("config")).await.unwrap(), content);
}

#[tokio::test]
async fn privileged_creation_uses_privileged_write_and_holds_lock_through_commit() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = privileged_managed_file_ir(action_ir(&runtime, content));
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );

    let execution = runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await
        .unwrap();
    assert!(execution.privileged_operation.is_some());
    let destination = runtime.context().home_dir.join(".config/demo/config");
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::WritePrivileged(destination.clone()))
    );

    save_matching_privileged_receipt(&runtime, content, None).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
}

#[tokio::test]
async fn privileged_creation_cleanup_after_durable_receipt_needs_no_admin() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = privileged_managed_file_ir(action_ir(&runtime, content));
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await
        .unwrap();
    save_matching_privileged_receipt(&runtime, content, None).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    assert!(
        !recovery_plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
}

#[tokio::test]
async fn f18_copy_cleanup_requires_review_when_sync_restores_the_destination() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
    runtime.host().fail_write_after(&destination, 0);
    assert!(
        runtime
            .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
            .await
            .is_err()
    );
    let cleanup = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(&cleanup, PlanActionV1::None, "app_recovery_resource_absent");
    let approval = PlanApprovalV1::for_reviewed_plan(&cleanup).unwrap();
    crate::runtime::tests::assert_save_after_locked_review_stops_recovery(
        runtime.host(),
        &destination,
        content,
        &journal,
        runtime.recover_app_operation_approved(&approval),
    )
    .await;
    let fresh = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &fresh,
        PlanActionV1::Remove,
        "app_recovery_remove_created_file",
    );
    assert_eq!(
        approve_and_recover(&runtime, &fresh)
            .await
            .summary
            .rolled_back,
        1
    );
    assert!(
        runtime
            .host()
            .read(&destination)
            .await
            .unwrap_err()
            .is_not_found()
    );
}

#[tokio::test]
async fn interrupted_creation_rolls_back_only_after_a_fresh_recovery_plan() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    assert!(
        runtime
            .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
            .await
            .is_err()
    );
    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_eq!(recovery_plan.operation, PlanOperationV1::AppRecovery);
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(recovered.rolled_back_actions, vec!["action-1"]);
    assert!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".config/demo/config"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recovery_preserves_a_created_file_after_its_receipt_is_durable() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await
        .unwrap();
    save_matching_receipt(&runtime, content).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"app_recovery_receipt_already_committed".to_string())
            && step.action == PlanActionV1::None
    }));
    assert!(recovery_plan.steps.iter().any(|step| {
        step.target == "app"
            && step.resource.as_deref() == Some("operation-journal")
            && step.action == PlanActionV1::Remove
            && step
                .diagnostic_codes
                .contains(&"app_recovery_clear_journal".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery_plan).unwrap();
    crate::runtime::tests::assert_recovery_rechecks_manifest(
        runtime.host(),
        &runtime.context().shine_dir.join("app-manifest.toml"),
        &runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE),
        runtime.recover_app_operation_approved(&approval),
    )
    .await;
    let fresh = runtime.plan_app_operation_recovery().await.unwrap();
    assert_ne!(fresh.inputs.state, recovery_plan.inputs.state);
    let recovered = approve_and_recover(&runtime, &fresh).await;
    assert!(recovered.rolled_back_actions.is_empty());
    assert_eq!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".config/demo/config"))
            .await
            .unwrap(),
        content
    );
}

#[tokio::test]
async fn recovery_plan_blocks_after_the_created_file_is_modified() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    runtime
        .host()
        .put_file(&destination, b"user-change".to_vec());
    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert!(recovery_plan.steps.iter().any(|step| {
        step.target == "app"
            && step.resource.as_deref() == Some("operation-journal")
            && step.action == PlanActionV1::Preserve
            && step
                .diagnostic_codes
                .contains(&"app_recovery_journal_preserved".to_string())
    }));
    assert_eq!(
        PlanApprovalV1::for_reviewed_plan(&recovery_plan),
        Err(crate::plan::PlanApprovalError::PlanNotReady)
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        b"user-change"
    );
}

#[tokio::test]
async fn creation_recovery_blocks_a_symlink_even_when_target_bytes_match() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let symlink_target = runtime.context().home_dir.join("same-managed-content");
    runtime.host().remove_file(&destination).await.unwrap();
    runtime.host().put_file(&symlink_target, content.to_vec());
    runtime
        .host()
        .symlink(&symlink_target, &destination)
        .await
        .unwrap();

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_user_modified",
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
}

const ORIGINAL_BYTES: &[u8] = b"user-original";
const MANAGED_BYTES: &[u8] = b"managed-content";

fn seed_backup_creation(runtime: &CoreRuntime<InMemoryHost>) -> (PathBuf, PathBuf, ActionIrV1) {
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let backup = crate::install::backup_path(&destination);
    runtime
        .host()
        .put_file(&destination, ORIGINAL_BYTES.to_vec());
    let ir = ActionIrV1::new(
        "operation-backup",
        vec![DeclarativeActionV1::create_managed_file_with_backup(
            "action-backup",
            "app/demo",
            "config",
            ManagedFileCreationWithBackupSpecV1 {
                destination: destination.clone(),
                backup: backup.clone(),
                original_hash: hash_content(ORIGINAL_BYTES),
                desired_hash: hash_content(MANAGED_BYTES),
                requires_admin: false,
            },
        )],
    );
    (destination, backup, ir)
}

async fn execute_backup_creation(
    runtime: &CoreRuntime<InMemoryHost>,
    ir: ActionIrV1,
) -> Result<AppOperationExecutionV1> {
    let (plan, approval) = approved_install_plan(runtime, &ir);
    runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, MANAGED_BYTES)
        .await
}

#[tokio::test]
async fn backup_creation_commits_only_after_receipt_owns_both_paths() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);

    let (mut plan, _) = approved_install_plan(&runtime, &ir);
    plan.operation = PlanOperationV1::Upgrade;
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    assert!(
        runtime
            .execute_app_managed_file_creation_approved(&plan, &approval, ir.clone(), MANAGED_BYTES)
            .await
            .is_err()
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );

    let execution = execute_backup_creation(&runtime, ir).await.unwrap();
    assert_eq!(execution.backup.as_ref(), Some(&backup));
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
    assert!(
        runtime
            .commit_app_managed_file_operation(&execution)
            .await
            .is_err()
    );

    save_matching_receipt_with_backup(&runtime, MANAGED_BYTES, Some(backup.clone())).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert!(read_journal(&runtime).await.unwrap_err().is_not_found());
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
}

#[tokio::test]
async fn failed_backup_rename_leaves_original_and_recovery_clears_journal() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    runtime.host().fail_rename_after(&destination, &backup, 0);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::None,
        "app_recovery_backup_creation_not_started",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );
    assert!(runtime.host().read(&backup).await.is_err());
}

#[tokio::test]
async fn f18_copy_backup_requires_review_when_sync_restores_the_destination() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    runtime.host().fail_write_after(&destination, 0);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    crate::runtime::tests::assert_save_after_locked_review_stops_recovery(
        runtime.host(),
        &destination,
        MANAGED_BYTES,
        &runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE),
        runtime.recover_app_operation_approved(&approval),
    )
    .await;
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
    let fresh = runtime.plan_app_operation_recovery().await.unwrap();
    assert_ne!(fresh.permissions, plan.permissions);
    approve_and_recover(&runtime, &fresh).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );
}

#[tokio::test]
async fn interruption_after_backup_rename_restores_original() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    runtime.host().fail_write_after(&destination, 0);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_backup",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );
    assert!(runtime.host().read(&backup).await.is_err());
}

#[tokio::test]
async fn interruption_after_managed_write_removes_it_before_restoring_backup() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    fail_journal_write_after(&runtime, 1);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );
    assert!(runtime.host().read(&backup).await.is_err());
}

#[tokio::test]
async fn privileged_backup_creation_recovery_uses_privileged_paths() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    fail_journal_write_after(&runtime, 1);
    let ir = privileged_managed_file_ir(ir);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(
        recovery_plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        ORIGINAL_BYTES
    );
    assert!(runtime.host().read(&backup).await.is_err());
    let operations = runtime.host().operations();
    assert!(operations.contains(&HostOperation::RemovePrivileged(destination.clone())));
    assert!(operations.contains(&HostOperation::MovePrivileged {
        from: backup,
        to: destination,
    }));
}

#[tokio::test]
async fn backup_recovery_blocks_when_either_path_changed() {
    for change_backup in [false, true] {
        let runtime = runtime();
        let (destination, backup, ir) = seed_backup_creation(&runtime);
        fail_journal_write_after(&runtime, 1);
        assert!(execute_backup_creation(&runtime, ir).await.is_err());
        runtime.host().put_file(
            if change_backup { &backup } else { &destination },
            b"user-change".to_vec(),
        );

        let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
        assert!(!recovery_plan.is_ready());
        assert_recovery_step(
            &recovery_plan,
            PlanActionV1::Blocked,
            "app_recovery_backup_state_changed",
        );
        assert_eq!(
            runtime
                .host()
                .read(if change_backup { &backup } else { &destination })
                .await
                .unwrap(),
            b"user-change"
        );
    }
}

#[tokio::test]
async fn backup_recovery_blocks_a_symlink_even_when_target_bytes_match() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    let symlink_target = runtime.context().home_dir.join("same-content");
    fail_journal_write_after(&runtime, 1);
    assert!(execute_backup_creation(&runtime, ir).await.is_err());
    runtime.host().remove_file(&backup).await.unwrap();
    runtime
        .host()
        .put_file(&symlink_target, ORIGINAL_BYTES.to_vec());
    runtime
        .host()
        .symlink(&symlink_target, &backup)
        .await
        .unwrap();

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_backup_state_changed",
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
}

#[tokio::test]
async fn recovery_preserves_backup_creation_after_receipt_is_durable() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    execute_backup_creation(&runtime, ir).await.unwrap();
    save_matching_receipt_with_backup(&runtime, MANAGED_BYTES, Some(backup.clone())).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert!(recovered.rolled_back_actions.is_empty());
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
}

#[tokio::test]
async fn backup_recovery_blocks_on_a_mismatched_ownership_receipt() {
    let runtime = runtime();
    let (destination, backup, ir) = seed_backup_creation(&runtime);
    execute_backup_creation(&runtime, ir).await.unwrap();
    save_matching_receipt_with_backup(&runtime, MANAGED_BYTES, None).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_receipt_conflict",
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        MANAGED_BYTES
    );
    assert_eq!(runtime.host().read(&backup).await.unwrap(), ORIGINAL_BYTES);
}

#[tokio::test]
async fn old_app_journal_cannot_authorize_removing_a_shine_lock() {
    for name in [
        "app-lifecycle.lock",
        "config-write.lock",
        ".config.toml.shine.lock",
    ] {
        assert_reserved_lock_survives_recovery(name).await;
    }
}

async fn assert_reserved_lock_survives_recovery(name: &str) {
    let runtime = runtime();
    let state = &runtime.context().shine_dir;
    let lock = state.join(name);
    let ir = ActionIrV1::new(
        "old-install",
        vec![DeclarativeActionV1::create_managed_file(
            "create",
            "app/demo",
            "config",
            lock.clone(),
            hash_content(b""),
            false,
        )],
    );
    let (_, approval) = approved_install_plan(&runtime, &ir);
    let journal = AppOperationJournalV1::new(ir, approval);
    runtime.host().put_file(&lock, vec![]);
    save_app_operation_journal(runtime.host(), state, &journal)
        .await
        .unwrap();
    let before = read_journal(&runtime).await.unwrap();
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &plan,
        PlanActionV1::Blocked,
        "app_recovery_receipt_conflict",
    );
    assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
    assert_eq!(read_journal(&runtime).await.unwrap(), before);
    assert!(runtime.host().read(&lock).await.unwrap().is_empty());
}

#[tokio::test]
async fn future_journal_schema_fails_before_recovery_mutation() {
    let runtime = runtime();
    let content = b"managed-content";
    let ir = action_ir(&runtime, content);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_creation_approved(&plan, &approval, ir, content)
        .await;
    let journal_path = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
    let journal = String::from_utf8(runtime.host().read(&journal_path).await.unwrap()).unwrap();
    runtime.host().put_file(
        &journal_path,
        journal
            .replacen("schema_version = 1", "schema_version = 99", 1)
            .into_bytes(),
    );
    assert!(runtime.plan_app_operation_recovery().await.is_err());
    assert_eq!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".config/demo/config"))
            .await
            .unwrap(),
        content
    );
}

#[tokio::test]
async fn managed_update_retains_previous_bytes_until_receipt_commit() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = update_action_ir(&runtime, original, content);
    let (plan, approval) = approved_update_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, content, &BTreeMap::new())
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), original);
    let journal = String::from_utf8(read_journal(&runtime).await.unwrap()).unwrap();
    assert!(!journal.contains("previous-managed"));
    assert!(!journal.contains("next-managed"));

    save_matching_receipt(&runtime, content).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(read_journal(&runtime).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn committed_update_keeps_rollback_claimed_by_another_receipt() {
    let runtime = runtime();
    let (_, rollback) = seed_receipted_file(&runtime, b"old", b"old").await;
    let ir = update_action_ir(&runtime, b"old", b"new");
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    let execution = runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, b"new", &BTreeMap::new())
        .await
        .unwrap();
    save_matching_receipt(&runtime, b"new").await;
    let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    manifest.entries.push(AppEntry {
        source: "app/other/keep".into(),
        destination: rollback.clone(),
        content_hash: hash_content(b"old"),
        ..manifest.entries[0].clone()
    });
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(
        runtime
            .commit_app_managed_file_operation(&execution)
            .await
            .is_err()
    );
    let recovery = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery,
        PlanActionV1::Blocked,
        "app_recovery_receipt_conflict",
    );
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"old");
    assert!(read_journal(&runtime).await.is_ok());
}

#[tokio::test]
async fn privileged_update_uses_locked_privileged_move_write_mode_and_cleanup() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, original.to_vec());
    runtime
        .host()
        .set_mode(&destination, 0o100600)
        .await
        .unwrap();
    save_matching_privileged_receipt(&runtime, original, None).await;
    let mut ir = privileged_managed_file_ir(update_action_ir(&runtime, original, content));
    if let ActionKindV1::UpdateManagedFile { original_mode, .. } = &mut ir.actions[0].kind {
        *original_mode = Some(0o100600);
    }
    let (plan, approval) = approved_update_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, content, &BTreeMap::new())
        .await
        .unwrap();
    assert!(execution.privileged_operation.is_some());
    save_matching_privileged_receipt(&runtime, content, None).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();

    runtime
        .host()
        .assert_privileged_update(destination, rollback)
        .await;
}

#[tokio::test]
async fn interrupted_managed_update_restores_previous_receipt_bytes() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = update_action_ir(&runtime, original, content);
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    assert!(
        runtime
            .execute_app_managed_file_update_approved(
                &plan,
                &approval,
                ir,
                content,
                &BTreeMap::new()
            )
            .await
            .is_err()
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_previous_managed_file",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(recovered.rolled_back_actions, vec!["action-update"]);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn managed_update_recovery_blocks_changed_rollback_material() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = update_action_ir(&runtime, original, content);
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, content, &BTreeMap::new())
        .await;
    runtime.host().put_file(&rollback, b"user-change".to_vec());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_rollback_state_changed",
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"user-change"
    );
}

#[tokio::test]
async fn managed_update_recovery_blocks_a_rollback_mode_change() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = update_action_ir(&runtime, original, content);
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, content, &BTreeMap::new())
        .await;
    runtime.host().set_mode(&rollback, 0o100600).await.unwrap();

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_rollback_state_changed",
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), original);
}

#[tokio::test]
async fn recovery_after_update_receipt_commit_cleans_only_rollback_material() {
    let runtime = runtime();
    let original = b"previous-managed";
    let content = b"next-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = update_action_ir(&runtime, original, content);
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_update_approved(&plan, &approval, ir, content, &BTreeMap::new())
        .await
        .unwrap();
    save_matching_receipt(&runtime, content).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Remove,
        "app_recovery_remove_committed_rollback",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert!(recovered.rolled_back_actions.is_empty());
    assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn f18_committed_json_merge_cleans_only_unchanged_rollback() {
    let runtime = runtime();
    let host = runtime.host();
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
    let original = br#"{"proxy":"old","containersProxy":"old","theme":"light"}"#;
    let source = br#"{"proxy":"new","containersProxy":"new"}"#;
    host.put_file(&destination, original.to_vec());
    save_json_receipt(&runtime, original).await;
    let previous = managed_json_hash(original, &json_keys()).unwrap();
    let ir = json_merge_action_ir(&runtime, Some(original), Some(previous), source);
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    runtime
        .execute_app_managed_json_merge_approved(&plan, &approval, ir, source)
        .await
        .unwrap();
    save_json_receipt(&runtime, source).await;
    let edited = br#"{"proxy":"new","containersProxy":"new","theme":"dark"}"#;
    host.put_file(&destination, edited.to_vec());
    let evidence = host.read(&journal).await.unwrap();
    assert_eq!(host.read(&rollback).await.unwrap(), original);

    host.put_file(&rollback, b"changed".to_vec());
    let blocked = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!blocked.is_ready());
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    assert_eq!(host.read(&rollback).await.unwrap(), b"changed");
    host.put_file(&rollback, original.to_vec());

    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &plan,
        PlanActionV1::Remove,
        "app_recovery_remove_committed_json_rollback",
    );
    let report = approve_and_recover(&runtime, &plan).await;
    assert!(report.rolled_back_actions.is_empty());
    assert_eq!(report.summary.committed_cleanup, 1);
    assert_eq!(report.summary.rolled_back, 0);
    assert!(!report.private_files);
    assert_eq!(host.read(&destination).await.unwrap(), edited);
    assert!(host.read(&rollback).await.unwrap_err().is_not_found());
    assert!(host.read(&journal).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn interrupted_json_update_restores_only_managed_keys() {
    interrupted_json_update(false).await;
}

#[tokio::test]
async fn interrupted_json_update_retries_final_journal_cleanup() {
    interrupted_json_update(true).await;
}

async fn interrupted_json_update(fail_journal_cleanup: bool) {
    let runtime = runtime();
    let previous_source = br#"{"proxy":{"mode":"old"},"containersProxy":{"mode":"old"}}"#;
    let next_source = br#"{"proxy":{"mode":"new"},"containersProxy":{"mode":"new"}}"#;
    let original = br#"{"proxy":{"mode":"old"},"containersProxy":{"mode":"old"},"theme":"light"}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, original.to_vec());
    save_json_receipt(&runtime, previous_source).await;
    let ir = json_merge_action_ir(
        &runtime,
        Some(original),
        Some(managed_json_hash(previous_source, &json_keys()).unwrap()),
        next_source,
    );
    let (plan, approval) = approved_update_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    assert!(
        runtime
            .execute_app_managed_json_merge_approved(&plan, &approval, ir, next_source)
            .await
            .is_err()
    );
    runtime.host().put_file(
        &destination,
        br#"{"proxy":{"mode":"new"},"containersProxy":{"mode":"new"},"theme":"dark","zoom":2,"profile":18446744073709551617}"#
            .to_vec(),
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"app_recovery_restore_json_managed_keys".to_string())
    }));
    if fail_journal_cleanup {
        crate::runtime::tests::assert_json_journal_cleanup_retry(
            &runtime,
            &recovery_plan,
            &destination,
        )
        .await;
        return;
    }
    // A retry after restoring the keys must only clean the remaining backup.
    runtime.host().fail_remove_after(&rollback, 0);
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery_plan).unwrap();
    assert!(
        runtime
            .recover_app_operation_approved(&approval)
            .await
            .is_err()
    );
    let before_retry = runtime.host().read(&destination).await.unwrap();
    let retry = runtime.plan_app_operation_recovery().await.unwrap();
    let report = approve_and_recover(&runtime, &retry).await;
    assert!(report.summary.restored_cleanup);
    assert_eq!(report.summary.rolled_back, 0);
    assert_eq!(report.summary.committed_cleanup, 0);

    let restored = runtime.host().read(&destination).await.unwrap();
    assert_eq!(restored, before_retry);
    assert!(
        std::str::from_utf8(&restored)
            .unwrap()
            .contains("18446744073709551617")
    );
    let restored = parse_json_object(&restored, "test JSON").unwrap();
    assert_eq!(restored["proxy"]["mode"], "old");
    assert_eq!(restored["containersProxy"]["mode"], "old");
    assert_eq!(restored["theme"], "dark");
    assert_eq!(restored["zoom"], 2);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn f18_json_publication_preserves_later_save_and_mode() {
    let rt = runtime();
    let original = br#"{"theme":"light","proxy":null}"#;
    let source = br#"{"proxy":"new","containersProxy":"new"}"#;
    let dest = rt.context().home_dir.join(".config/demo/config");
    let host = rt.host();
    host.put_file(&dest, original.to_vec());
    let ir = json_merge_action_ir(&rt, Some(original), None, source);
    let (plan, approval) = approved_install_plan(&rt, &ir);
    fail_journal_write_after(&rt, 1);
    assert!(
        rt.execute_app_managed_json_merge_approved(&plan, &approval, ir, source)
            .await
            .is_err()
    );
    host.set_mode(&dest, 0o100600).await.unwrap();
    let plan = rt.plan_app_operation_recovery().await.unwrap();
    let journal = read_journal(&rt).await.unwrap();
    let edit = br#"{"proxy":"local"}"#;
    host.save_after_write(&dest, &dest, edit);
    rt.recover_app_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap_err();
    assert_eq!(host.read(&dest).await.unwrap(), edit);
    assert_eq!(
        host.metadata(&dest).await.unwrap().unix_mode,
        Some(0o100644)
    );
    assert_eq!(read_journal(&rt).await.unwrap(), journal);
    assert_eq!(
        host.read(&managed_file_rollback_path(&dest)).await.unwrap(),
        original
    );
}

#[tokio::test]
async fn interrupted_json_install_keeps_backup_until_restored_keys_are_recorded() {
    let runtime = runtime();
    let original = br#"{"theme":"light","proxy":null}"#;
    let source = br#"{"proxy":"new","containersProxy":"new"}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    let host = runtime.host();
    host.put_file(&destination, original.to_vec());
    let ir = json_merge_action_ir(&runtime, Some(original), None, source);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    assert!(
        runtime
            .execute_app_managed_json_merge_approved(&plan, &approval, ir, source)
            .await
            .is_err()
    );
    host.put_file(
        &destination,
        br#"{"proxy":"new","containersProxy":"new","theme":"dark"}"#.to_vec(),
    );
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    fail_journal_write_after(&runtime, 0);
    assert!(
        runtime
            .recover_app_operation_approved(&approval)
            .await
            .is_err()
    );
    assert_eq!(host.read(&rollback).await.unwrap(), original);
    let cleanup = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(
        cleanup
            .steps
            .iter()
            .all(|step| step.action == PlanActionV1::Remove)
    );
    crate::runtime::tests::assert_json_autosave_requires_review(
        &runtime,
        &destination,
        br#"{"proxy":"new","containersProxy":"new","theme":"dark","zoom":4}"#,
    )
    .await;
    assert_eq!(host.read(&rollback).await.unwrap(), original);
    let retry = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(
        retry
            .steps
            .iter()
            .any(|step| step.action == PlanActionV1::Update)
    );
    crate::runtime::tests::assert_json_journal_cleanup_retry(&runtime, &retry, &destination).await;
    let restored = parse_json_object(&host.read(&destination).await.unwrap(), "test JSON").unwrap();
    assert_eq!(restored.get("proxy"), Some(&serde_json::Value::Null));
    assert_eq!(restored["zoom"], 4);
    assert!(!restored.contains_key("containersProxy"));
    assert_eq!(restored["theme"], "blue");
}

#[tokio::test]
async fn interrupted_json_creation_removes_only_created_keys() {
    let runtime = runtime();
    let source = br#"{"proxy":{"mode":"new"},"containersProxy":{"mode":"new"}}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let ir = json_merge_action_ir(&runtime, None, None, source);
    let (plan, approval) = approved_install_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_json_merge_approved(&plan, &approval, ir, source)
        .await;
    runtime.host().put_file(
        &destination,
        br#"{"proxy":{"mode":"new"},"containersProxy":{"mode":"new"},"theme":"dark"}"#.to_vec(),
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &recovery_plan).await;
    let restored = runtime.host().read(&destination).await.unwrap();
    let restored = parse_json_object(&restored, "test JSON").unwrap();
    assert_eq!(restored["theme"], "dark");
    assert!(!restored.contains_key("proxy"));
    assert!(!restored.contains_key("containersProxy"));
}

#[tokio::test]
async fn interrupted_json_removal_restores_receipt_and_only_managed_keys() {
    let runtime = runtime();
    let source = br#"{"proxy":{"mode":"managed"},"containersProxy":{"mode":"managed"}}"#;
    let current =
        br#"{"proxy":{"mode":"managed"},"containersProxy":{"mode":"managed"},"theme":"light"}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    runtime.host().put_file(&destination, current.to_vec());
    save_json_receipt(&runtime, source).await;
    let ir = json_remove_action_ir(&runtime, source, current);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_json_removal_approved(&plan, &approval, ir)
        .await;
    remove_matching_receipt(&runtime).await;
    crate::runtime::tests::assert_json_autosave_requires_review(
        &runtime,
        &destination,
        br#"{"theme":"dark","zoom":3}"#,
    )
    .await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    crate::runtime::tests::assert_json_journal_cleanup_retry(
        &runtime,
        &recovery_plan,
        &destination,
    )
    .await;
    let restored = runtime.host().read(&destination).await.unwrap();
    let restored = parse_json_object(&restored, "test JSON").unwrap();
    assert_eq!(restored["proxy"]["mode"], "managed");
    assert_eq!(restored["theme"], "blue");
    assert_eq!(restored["zoom"], 3);
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(matching_previous_app_receipt(
        &manifest,
        &json_remove_action_ir(&runtime, source, current).actions[0]
    ));
}

#[tokio::test]
async fn forced_json_removal_commits_key_removal_and_preserves_unmanaged_values() {
    let runtime = runtime();
    let receipt_source = br#"{"proxy":"managed","containersProxy":"managed"}"#;
    let current = br#"{"proxy":"user","containersProxy":"managed","theme":"dark"}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    runtime.host().put_file(&destination, current.to_vec());
    save_json_receipt(&runtime, receipt_source).await;
    let ir = json_remove_action_ir(&runtime, receipt_source, current);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    let execution = runtime
        .execute_app_managed_json_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert!(execution.forced);
    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    let remaining = runtime.host().read(&destination).await.unwrap();
    let remaining = parse_json_object(&remaining, "test JSON").unwrap();
    assert_eq!(remaining["theme"], "dark");
    assert!(!remaining.contains_key("proxy"));
    assert!(!remaining.contains_key("containersProxy"));
}

#[tokio::test]
async fn committed_json_removal_cleanup_preserves_new_user_owned_keys() {
    let runtime = runtime();
    let source = br#"{"proxy":"managed","containersProxy":"managed"}"#;
    let current = br#"{"proxy":"managed","containersProxy":"managed","theme":"light"}"#;
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, current.to_vec());
    save_json_receipt(&runtime, source).await;
    let ir = json_remove_action_ir(&runtime, source, current);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_json_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;
    mark_receipt_committed(&runtime, "action-json-remove").await;
    runtime.host().put_file(
        &destination,
        br#"{"proxy":"user-owned","theme":"dark"}"#.to_vec(),
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        br#"{"proxy":"user-owned","theme":"dark"}"#
    );
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn forced_removal_retains_modified_bytes_until_receipt_removal_commit() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let (destination, rollback) = seed_receipted_file(&runtime, current, managed).await;
    let ir = forced_remove_action_ir(&runtime, managed, current, None);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert!(execution.forced);
    assert!(execution.backup.is_none());
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), current);
    assert!(
        runtime
            .commit_app_managed_file_operation(&execution)
            .await
            .is_err()
    );

    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn interrupted_forced_removal_restores_modified_file_and_receipt() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let (destination, rollback) = seed_receipted_file(&runtime, current, managed).await;
    fail_journal_write_after(&runtime, 1);
    let ir = forced_remove_action_ir(&runtime, managed, current, None);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_forced_managed_file",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(recovered.rolled_back_actions, vec!["action-forced-remove"]);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), current);
    assert!(runtime.host().read(&rollback).await.is_err());
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(matching_previous_app_receipt(
        &manifest,
        &forced_remove_action_ir(&runtime, managed, current, None).actions[0]
    ));
}

#[tokio::test]
async fn forced_removal_receipt_gap_restores_modified_file_and_receipt() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let (destination, rollback) = seed_receipted_file(&runtime, current, managed).await;
    let ir = forced_remove_action_ir(&runtime, managed, current, None);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_forced_managed_file",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), current);
    assert!(runtime.host().read(&rollback).await.is_err());
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(matching_previous_app_receipt(
        &manifest,
        &forced_remove_action_ir(&runtime, managed, current, None).actions[0]
    ));
}

#[tokio::test]
async fn committed_forced_removal_recovery_cleans_only_exact_rollback() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let (destination, rollback) = seed_receipted_file(&runtime, current, managed).await;
    let ir = forced_remove_action_ir(&runtime, managed, current, None);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;
    mark_receipt_committed(&runtime, "action-forced-remove").await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Remove,
        "app_recovery_remove_committed_forced_rollback",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert!(recovered.rolled_back_actions.is_empty());
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn forced_removal_recovery_blocks_changed_modified_rollback() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let (destination, rollback) = seed_receipted_file(&runtime, current, managed).await;
    fail_journal_write_after(&runtime, 1);
    let ir = forced_remove_action_ir(&runtime, managed, current, None);
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    let _ = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await;
    runtime
        .host()
        .put_file(&rollback, b"changed-after-interruption".to_vec());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_forced_removal_state_changed",
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"changed-after-interruption"
    );
}

#[tokio::test]
async fn forced_backup_removal_commits_restored_user_file() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, current, managed, original).await;
    let ir = forced_remove_action_ir(&runtime, managed, current, Some(original));
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert!(execution.forced);
    assert_eq!(execution.backup.as_ref(), Some(&backup));
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), current);

    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn interrupted_forced_backup_removal_restores_modified_file_and_backup() {
    let runtime = runtime();
    let managed = b"managed";
    let current = b"user-modified";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, current, managed, original).await;
    fail_journal_write_after(&runtime, 1);
    let ir = forced_remove_action_ir(&runtime, managed, current, Some(original));
    let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_forced_file_and_backup",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), current);
    assert_eq!(runtime.host().read(&backup).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn interrupted_privileged_removal_requires_admin_and_uses_privileged_recovery_move() {
    let runtime = runtime();
    let managed = b"managed";
    let destination = runtime.context().home_dir.join(".config/demo/config");
    let rollback = managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, managed.to_vec());
    save_matching_privileged_receipt(&runtime, managed, None).await;
    fail_journal_write_after(&runtime, 1);
    let ir = privileged_removal_ir(remove_action_ir(&runtime, managed));
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    assert!(
        approval
            .approved_permissions
            .contains(&PermissionV1::Administrator)
    );
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::MovePrivileged {
                from: destination.clone(),
                to: rollback.clone(),
            })
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(
        recovery_plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), managed);
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::MovePrivileged {
                from: rollback,
                to: destination,
            })
    );
}

#[tokio::test]
async fn privileged_removal_holds_one_admin_lock_through_receipt_commit() {
    let runtime = runtime();
    let managed = b"managed";
    let destination = runtime.context().home_dir.join(".config/demo/config");
    runtime.host().put_file(&destination, managed.to_vec());
    save_matching_privileged_receipt(&runtime, managed, None).await;
    let ir = privileged_removal_ir(remove_action_ir(&runtime, managed));
    let (plan, approval) = approved_remove_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert!(execution.privileged_operation.is_some());
    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();

    assert_eq!(
        runtime
            .host()
            .operations()
            .iter()
            .filter(|operation| matches!(operation, HostOperation::AcquirePrivilegedOperation))
            .count(),
        1
    );
}

#[tokio::test]
async fn privileged_removal_receipt_only_recovery_does_not_request_admin() {
    let runtime = runtime();
    let managed = b"managed";
    let destination = runtime.context().home_dir.join(".config/demo/config");
    runtime.host().put_file(&destination, managed.to_vec());
    save_matching_privileged_receipt(&runtime, managed, None).await;
    let ir = privileged_removal_ir(remove_action_ir(&runtime, managed));
    let (_plan, approval) = approved_remove_plan(&runtime, &ir);
    let journal = AppOperationJournalV1::new(ir, approval);
    save_app_operation_journal(runtime.host(), &runtime.context().shine_dir, &journal)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_removed_receipt",
    );
    assert!(
        !recovery_plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), managed);
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(manifest.entries[0].requires_admin);
    assert!(
        !runtime.host().operations().iter().any(|operation| matches!(
            operation,
            HostOperation::MovePrivileged { .. } | HostOperation::RemovePrivileged(_)
        ))
    );
}

#[tokio::test]
async fn managed_removal_retains_previous_bytes_until_receipt_removal_commit() {
    let runtime = runtime();
    let original = b"previous-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = remove_action_ir(&runtime, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), original);
    let journal = String::from_utf8(read_journal(&runtime).await.unwrap()).unwrap();
    assert!(!journal.contains("previous-managed"));

    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(read_journal(&runtime).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn interrupted_managed_removal_restores_file_while_receipt_remains() {
    let runtime = runtime();
    let original = b"previous-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = remove_action_ir(&runtime, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), original);

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_removed_managed_file",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(recovered.rolled_back_actions, vec!["action-remove"]);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn f18_app_save_during_receipt_repair_preserves_files_and_journal() {
    for forced in [false, true] {
        let runtime = runtime();
        let original = b"previous-managed";
        let current = if forced {
            b"user-modified".as_slice()
        } else {
            original
        };
        let (destination, rollback) = seed_receipted_file(&runtime, current, original).await;
        let (ir, plan, approval) = if forced {
            let ir = forced_remove_action_ir(&runtime, original, current, None);
            let (plan, approval) = approved_forced_remove_plan(&runtime, &ir);
            (ir, plan, approval)
        } else {
            let ir = remove_action_ir(&runtime, original);
            let (plan, approval) = approved_remove_plan(&runtime, &ir);
            (ir, plan, approval)
        };
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .unwrap();
        remove_matching_receipt(&runtime).await;
        let host = runtime.host();
        let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
        let evidence = host.read(&journal).await.unwrap();
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        host.save_after_write(
            &runtime.context().shine_dir.join("app-manifest.toml"),
            &destination,
            b"new user save",
        );
        let error = runtime
            .recover_app_operation_approved(&approval)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<crate::plan::PlanApprovalError>(),
            Some(&crate::plan::PlanApprovalError::PlanChanged)
        );
        assert_eq!(host.read(&destination).await.unwrap(), b"new user save");
        assert_eq!(host.read(&rollback).await.unwrap(), current);
        assert_eq!(host.read(&journal).await.unwrap(), evidence);
        assert!(
            !runtime
                .plan_app_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        host.remove_file(&destination).await.unwrap();
        let fresh = runtime.plan_app_operation_recovery().await.unwrap();
        approve_and_recover(&runtime, &fresh).await;
        assert_eq!(host.read(&destination).await.unwrap(), current);
    }
}

#[tokio::test]
async fn removal_receipt_absence_without_marker_rolls_back_file_and_receipt() {
    let runtime = runtime();
    let original = b"previous-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = remove_action_ir(&runtime, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_removed_file_and_receipt",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(matching_previous_app_receipt(
        &manifest,
        &remove_action_ir(&runtime, original).actions[0]
    ));
}

#[tokio::test]
async fn removal_receipt_commit_marker_allows_rollback_cleanup() {
    let runtime = runtime();
    let original = b"previous-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = remove_action_ir(&runtime, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;

    mark_receipt_committed(&runtime, "action-remove").await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Remove,
        "app_recovery_remove_committed_removal_rollback",
    );
    let recovered = approve_and_recover(&runtime, &recovery_plan).await;
    assert!(recovered.rolled_back_actions.is_empty());
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn backup_restoring_removal_commits_only_after_receipt_removal() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, managed, managed, original).await;
    let ir = backup_remove_action_ir(&runtime, managed, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);

    let execution = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    assert_eq!(execution.backup.as_ref(), Some(&backup));
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), managed);
    assert!(
        runtime
            .commit_app_managed_file_operation(&execution)
            .await
            .is_err()
    );

    remove_matching_receipt(&runtime).await;
    runtime
        .commit_app_managed_file_operation(&execution)
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(read_journal(&runtime).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn interruption_between_removal_renames_restores_managed_file() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, managed, managed, original).await;
    runtime.host().fail_rename_after(&backup, &destination, 0);
    let ir = backup_remove_action_ir(&runtime, managed, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&backup).await.unwrap(), original);
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), managed);

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_backup_removal_managed_file",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), managed);
    assert_eq!(runtime.host().read(&backup).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
}

async fn interrupt_backup_removal(
    runtime: &CoreRuntime<InMemoryHost>,
    managed: &[u8],
    original: &[u8],
) -> (PathBuf, PathBuf, PathBuf) {
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(runtime, managed, managed, original).await;
    fail_journal_write_after(runtime, 1);
    let ir = backup_remove_action_ir(runtime, managed, original);
    let (plan, approval) = approved_remove_plan(runtime, &ir);
    assert!(
        runtime
            .execute_app_managed_file_removal_approved(&plan, &approval, ir)
            .await
            .is_err()
    );
    (destination, backup, rollback)
}

#[tokio::test]
async fn f18_app_save_between_recovery_moves_preserves_both_copies() {
    let runtime = runtime();
    let (dest, backup, rollback) =
        interrupt_backup_removal(&runtime, b"managed", b"original").await;
    let host = runtime.host();
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
    let evidence = host.read(&journal).await.unwrap();
    host.save_after_remove(&dest, &dest, b"new save");
    runtime
        .recover_app_operation_approved(&PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
        .await
        .unwrap_err();
    assert_eq!(host.read(&dest).await.unwrap(), b"new save");
    assert_eq!(host.read(&backup).await.unwrap(), b"original");
    assert_eq!(host.read(&rollback).await.unwrap(), b"managed");
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    host.remove_file(&dest).await.unwrap();
    let fresh = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &fresh).await;
    assert_eq!(host.read(&dest).await.unwrap(), b"managed");
}

#[tokio::test]
async fn interruption_after_backup_restoration_recreates_pre_uninstall_state() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, backup, rollback) =
        interrupt_backup_removal(&runtime, managed, original).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), managed);

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), managed);
    assert_eq!(runtime.host().read(&backup).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn backup_removal_receipt_gap_restores_file_backup_and_receipt() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, managed, managed, original).await;
    let ir = backup_remove_action_ir(&runtime, managed, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Update,
        "app_recovery_restore_backup_removal_file_and_backup",
    );
    let host = runtime.host();
    let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
    let evidence = host.read(&journal).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&recovery_plan).unwrap();
    host.save_after_write(
        &runtime.context().shine_dir.join("app-manifest.toml"),
        &backup,
        b"new backup",
    );
    let error = runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_eq!(host.read(&backup).await.unwrap(), b"new backup");
    assert_eq!(host.read(&destination).await.unwrap(), original);
    assert_eq!(host.read(&rollback).await.unwrap(), managed);
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    host.remove_file(&backup).await.unwrap();
    let fresh = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover(&runtime, &fresh).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), managed);
    assert_eq!(runtime.host().read(&backup).await.unwrap(), original);
    assert!(runtime.host().read(&rollback).await.is_err());
    let (manifest, _) = load_app_manifest_receipts(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert!(matching_previous_app_receipt(
        &manifest,
        &backup_remove_action_ir(&runtime, managed, original).actions[0]
    ));
}

#[tokio::test]
async fn committed_backup_removal_recovery_keeps_user_file_and_cleans_rollback() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, backup, rollback) =
        seed_receipted_file_with_backup(&runtime, managed, managed, original).await;
    let ir = backup_remove_action_ir(&runtime, managed, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await
        .unwrap();
    remove_matching_receipt(&runtime).await;
    mark_receipt_committed(&runtime, "action-remove-with-backup").await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Remove,
        "app_recovery_remove_committed_backup_removal_rollback",
    );
    approve_and_recover(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn backup_removal_recovery_blocks_changed_restored_user_file() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, _, _) = interrupt_backup_removal(&runtime, managed, original).await;
    runtime
        .host()
        .put_file(&destination, b"user-changed-after-restore".to_vec());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_backup_removal_state_changed",
    );
    assert_eq!(
        runtime.host().read(&destination).await.unwrap(),
        b"user-changed-after-restore"
    );
}

#[tokio::test]
async fn backup_removal_recovery_blocks_a_restored_user_file_mode_change() {
    let runtime = runtime();
    let managed = b"managed";
    let original = b"user-original";
    let (destination, _, _) = interrupt_backup_removal(&runtime, managed, original).await;
    runtime
        .host()
        .set_mode(&destination, 0o100600)
        .await
        .unwrap();

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_backup_removal_state_changed",
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), original);
}

#[tokio::test]
async fn managed_removal_recovery_blocks_changed_rollback_material() {
    let runtime = runtime();
    let original = b"previous-managed";
    let (destination, rollback) = seed_receipted_file(&runtime, original, original).await;
    let ir = remove_action_ir(&runtime, original);
    let (plan, approval) = approved_remove_plan(&runtime, &ir);
    fail_journal_write_after(&runtime, 1);
    let _ = runtime
        .execute_app_managed_file_removal_approved(&plan, &approval, ir)
        .await;
    runtime.host().put_file(&rollback, b"user-change".to_vec());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(!recovery_plan.is_ready());
    assert_recovery_step(
        &recovery_plan,
        PlanActionV1::Blocked,
        "app_recovery_removal_state_changed",
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(
        runtime.host().read(&rollback).await.unwrap(),
        b"user-change"
    );
}

#[test]
fn json_relocation_recovery_preserves_unrelated_values_but_blocks_managed_changes() {
    let original = br#"{"proxy":"previous","theme":"light"}"#;
    let previous = RecoveryFileObservation::Regular(br#"{"theme":"dark","zoom":2}"#.to_vec(), None);
    let rollback = RecoveryFileObservation::Regular(original.to_vec(), None);
    let desired =
        RecoveryFileObservation::Regular(br#"{"proxy":"next","font":"large"}"#.to_vec(), None);
    let previous_keys = vec!["proxy".to_string()];
    let desired_keys = vec!["proxy".to_string()];
    let desired_hash = managed_json_hash(br#"{"proxy":"next"}"#, &desired_keys).unwrap();
    assert_eq!(
        assess_json_relocation_recovery(
            &previous,
            &rollback,
            &desired,
            true,
            Some(hash_content(original)),
            None,
            &previous_keys,
            desired_hash,
            &desired_keys,
            false,
            JournalActionStateV1::Prepared,
        )
        .unwrap(),
        JsonRelocationRecoveryAssessment::Uncommitted {
            previous: Some(JsonRecoveryAssessment::RestoreKeys),
            desired: JsonRecoveryAssessment::RemoveCreatedKeys,
        }
    );

    let changed_desired = RecoveryFileObservation::Regular(
        br#"{"proxy":"user-changed","font":"large"}"#.to_vec(),
        None,
    );
    assert_eq!(
        assess_json_relocation_recovery(
            &previous,
            &rollback,
            &changed_desired,
            true,
            Some(hash_content(original)),
            None,
            &previous_keys,
            desired_hash,
            &desired_keys,
            false,
            JournalActionStateV1::Prepared,
        )
        .unwrap(),
        JsonRelocationRecoveryAssessment::Blocked
    );
}
