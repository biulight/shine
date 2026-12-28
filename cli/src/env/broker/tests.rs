use super::*;
use shine_core::runtime::{FileSystemHost, RealHost};

async fn expect_waiting<F: Future>(operation: F) -> std::pin::Pin<Box<F>> {
    let mut pending = Box::pin(operation);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
            .await
            .is_err(),
        "policy operation completed while the store lock was held"
    );
    pending
}

#[tokio::test]
async fn reviewed_policy_updates_recheck_revocation_and_preserve_unrelated_changes() {
    let dir = crate::test_support::make_temp_dir("shine-broker-contention").await;
    let config = Config::new_for_test(&dir);
    let request = snapshot();
    let initial = plan_remote_enrollment(
        &PolicyStore::default(),
        "dev",
        &request,
        &["API_TOKEN".into()],
        &["bun".into(), "test".into()],
        None,
    )
    .unwrap();
    apply_remote_enrollment(&config, &initial).await.unwrap();
    let mut candidate = initial.candidate.clone();
    candidate.project = "updated".into();
    let plan = RemoteEnrollmentPlan {
        name: initial.name.clone(),
        candidate,
        previous: Some(initial.candidate.clone()),
    };

    let lock_path = dir.join("ssh-secret-broker.lock");
    let lock_store = async || RealHost.acquire_operation_lock(&lock_path).await.unwrap();
    let guard = lock_store().await;
    let apply = expect_waiting(apply_remote_enrollment(&config, &plan)).await;
    // Model a revocation that completed while the reviewed update was waiting.
    save_store(&config, &PolicyStore::default()).await.unwrap();
    drop(guard);
    assert!(
        apply
            .await
            .unwrap_err()
            .to_string()
            .contains("no longer exists")
    );
    assert!(load_store(&config).await.unwrap().policies.is_empty());

    apply_remote_enrollment(&config, &initial).await.unwrap();
    let mut unrelated = initial.candidate.clone();
    unrelated.name = "unrelated".into();
    unrelated.ssh_target = "other".into();
    let guard = lock_store().await;
    let apply = expect_waiting(apply_remote_enrollment(&config, &plan)).await;
    save_store(
        &config,
        &PolicyStore {
            policies: vec![initial.candidate.clone(), unrelated.clone()],
            ..PolicyStore::default()
        },
    )
    .await
    .unwrap();
    drop(guard);
    apply.await.unwrap();
    let store = load_store(&config).await.unwrap();
    assert_eq!(store.policies, [plan.candidate.clone(), unrelated.clone()]);

    let guard = lock_store().await;
    let remove = expect_waiting(handle_policy_remove(&config, &plan.name)).await;
    save_store(
        &config,
        &PolicyStore {
            policies: vec![unrelated.clone()],
            ..PolicyStore::default()
        },
    )
    .await
    .unwrap();
    drop(guard);
    assert!(remove.await.is_err());
    assert_eq!(load_store(&config).await.unwrap().policies, [unrelated]);
    tokio::fs::remove_dir_all(dir).await.unwrap();
}

fn snapshot() -> WorkspaceSnapshot {
    WorkspaceSnapshot {
            workspace_path: std::env::temp_dir()
                .join("srv/api/shine.workspace.toml")
                .to_string_lossy()
                .into_owned(),
            workspace_contents: "version = 1\n[env]\nfiles = [\"env/development.toml\"]\n".into(),
            mode: "development".into(),
            override_process_env: false,
            sources: vec![SourceSnapshot {
                path: "env/development.toml".into(),
                contents: "version = 1\n[plain]\nPUBLIC = \"x\"\n[secret]\nAPI_TOKEN = true\nNPM_TOKEN = true\n[payload]\ndata = \"ciphertext\"\n".into(),
            }],
        }
}

fn policy_store(snapshot: &WorkspaceSnapshot, name: &str) -> PolicyStore {
    let allow = allow_from_snapshot(
        snapshot,
        &["API_TOKEN".into()],
        &["bun".into(), "test".into()],
    )
    .unwrap();
    PolicyStore {
        policies: vec![BrokerPolicy {
            name: name.into(),
            ssh_target: "dev".into(),
            project: "api".into(),
            workspace_sha256: sha256(snapshot.workspace_contents.as_bytes()),
            remote_workspace: None,
            allow: vec![allow],
        }],
        ..PolicyStore::default()
    }
}

#[tokio::test]
async fn posix_workspace_binding_survives_policy_creation_and_reload_on_every_host() {
    let dir = crate::test_support::make_temp_dir("shine-broker-path").await;
    let config = Config::new_for_test(&dir);
    let workspace = dir.join("shine.workspace.toml");
    std::fs::write(&workspace, "version = 2\n[env]\nfiles = ['vars.toml']\n").unwrap();
    std::fs::write(dir.join("vars.toml"), &snapshot().sources[0].contents).unwrap();
    let remote = "/srv/api/shine.workspace.toml";
    let argv = ["bun".to_owned(), "test".to_owned()];
    let create = async |path: &str| {
        policy_from_workspace(
            "api",
            "dev",
            "api",
            &workspace,
            Some(path),
            "dev",
            &["API_TOKEN".into()],
            false,
            &argv,
        )
        .await
    };
    let mut store = PolicyStore {
        policies: vec![create(remote).await.unwrap()],
        ..PolicyStore::default()
    };
    let native = dir.join("old/../shine.workspace.toml");
    let mut legacy = create(native.to_str().unwrap()).await.unwrap();
    legacy.name = "legacy".into();
    legacy.ssh_target = "other".into();
    store.policies.push(legacy);
    save_store(&config, &store).await.unwrap();
    let loaded = load_store(&config).await.unwrap();
    let mut request = workspace::snapshot_for_broker(Some(&workspace), "dev")
        .await
        .unwrap();
    for path in [remote, "/srv/other/shine.workspace.toml", remote] {
        request.workspace_path = path.into();
        assert_eq!(
            match_workspace_request(&loaded, "dev", &request, &argv).is_ok(),
            path == remote
        );
    }
    request.workspace_path = native.to_str().unwrap().into();
    assert!(match_workspace_request(&loaded, "other", &request, &argv).is_ok());
    request.workspace_path = workspace.to_str().unwrap().into();
    assert!(match_workspace_request(&loaded, "other", &request, &argv).is_err());
    for invalid in [
        "relative/path",
        "C:relative",
        "/srv/\napi",
        #[cfg(windows)]
        "/srv/../api",
        #[cfg(windows)]
        r"/srv\api",
    ] {
        assert!(create(invalid).await.is_err(), "{invalid:?}");
        store.policies[0].remote_workspace = Some(invalid.into());
        assert!(policy::validate_store(&store).is_err(), "{invalid:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn allow_separates_declared_keys_from_release_subset() {
    let snapshot = snapshot();
    let allow = allow_from_snapshot(
        &snapshot,
        &["API_TOKEN".into()],
        &["bun".into(), "test".into()],
    )
    .unwrap();

    assert_eq!(allow.release, ["API_TOKEN"]);
    assert_eq!(
        allow.sources[0].declared_secrets,
        ["API_TOKEN", "NPM_TOKEN"]
    );
}

#[test]
fn all_declared_release_expands_to_a_stable_explicit_list() {
    let snapshot = snapshot();
    let release = resolve_release(&snapshot, &[], true).unwrap();
    assert_eq!(release, ["API_TOKEN", "NPM_TOKEN"]);

    assert!(resolve_release(&snapshot, &["API_TOKEN".into()], true).is_err());
    assert!(resolve_release(&snapshot, &[], false).is_err());
}

#[test]
fn policy_diff_retains_serialized_cr_values_without_normalizing_approval_inputs() {
    let initial = plan_remote_enrollment(
        &PolicyStore::default(),
        "dev",
        &snapshot(),
        &["API_TOKEN".into()],
        &["bun".into(), "test".into()],
        None,
    )
    .unwrap();
    let mut previous = initial.candidate;
    previous.allow[0].argv = vec!["old\r\nargument\r".into()];
    let mut candidate = previous.clone();
    candidate.allow[0].argv = vec!["new\r\nargument\r".into()];
    let plan = RemoteEnrollmentPlan {
        name: previous.name.clone(),
        candidate: candidate.clone(),
        previous: Some(previous.clone()),
    };
    let old = toml::to_string_pretty(&previous).unwrap();
    let new = toml::to_string_pretty(&candidate).unwrap();
    let diff = plan.diff().unwrap().unwrap();
    // Policy serialization remains the comparison boundary; it escapes CR as TOML data.
    assert!(!old.contains('\r') && !new.contains('\r'));
    assert_eq!(
        diff,
        similar::TextDiff::from_lines(&old, &new)
            .unified_diff()
            .to_string()
    );
    assert!(
        diff.contains("-old\\r\n+new\\r\n argument\\r\"\"\""),
        "{diff:?}"
    );
    assert!(!diff.contains("Line endings:"));
    assert_eq!(plan.previous.as_ref(), Some(&previous));
    assert_eq!(plan.candidate, candidate);
}

fn plan_dev_api_update(
    store: &PolicyStore,
    ssh_target: &str,
    snapshot: &WorkspaceSnapshot,
) -> Result<RemoteEnrollmentPlan> {
    let release = resolve_release(snapshot, &[], true)?;
    plan_remote_enrollment(
        store,
        ssh_target,
        snapshot,
        &release,
        &["bun".into(), "test".into()],
        Some("dev-api"),
    )
}

#[test]
fn trusted_remote_update_replaces_one_allow_and_preserves_policy_identity() {
    let original = snapshot();
    let mut store = policy_store(&original, "dev-api");
    store.policies[0].project = "friendly-api-name".into();
    store.policies[0].remote_workspace = Some(original.workspace_path.clone());
    let mut changed = original.clone();
    changed
        .workspace_contents
        .push_str("# new workspace revision\n");
    changed.sources[0].contents = changed.sources[0]
        .contents
        .replace("[payload]", "NEW_TOKEN = true\n[payload]");
    let plan = plan_dev_api_update(&store, "dev", &changed).unwrap();

    assert!(plan.previous.is_some());
    assert_eq!(plan.candidate.project, "friendly-api-name");
    assert_eq!(
        plan.candidate.remote_workspace.as_deref(),
        Some(original.workspace_path.as_str())
    );
    assert_eq!(
        plan.candidate.allow[0].release,
        ["API_TOKEN", "NEW_TOKEN", "NPM_TOKEN"]
    );
    assert!(plan.diff().unwrap().unwrap().contains("NEW_TOKEN"));
    let error = plan_dev_api_update(&store, "other-host", &changed).unwrap_err();
    assert!(error.to_string().contains("not the current SSH target"));
}

#[tokio::test]
async fn trusted_remote_update_applies_once_and_rejects_a_stale_preview() {
    let dir = crate::test_support::make_temp_dir("shine-broker-remote-update").await;
    let config = Config::new_for_test(&dir);
    let original = snapshot();
    let store = policy_store(&original, "dev-api");
    save_store(&config, &store).await.unwrap();

    let mut changed = original;
    changed.sources[0].contents = changed.sources[0]
        .contents
        .replace("[payload]", "NEW_TOKEN = true\n[payload]");
    let plan = plan_dev_api_update(&store, "dev", &changed).unwrap();

    apply_remote_enrollment(&config, &plan).await.unwrap();
    let loaded = load_store(&config).await.unwrap();
    assert_eq!(loaded.policies[0], plan.candidate);
    assert!(apply_remote_enrollment(&config, &plan).await.is_err());
    tokio::fs::remove_dir_all(dir).await.unwrap();
}

#[test]
fn exact_policy_match_rejects_changed_argv_or_source() {
    let snapshot = snapshot();
    let store = policy_store(&snapshot, "dev-api");

    let matched =
        match_workspace_request(&store, "dev", &snapshot, &["bun".into(), "test".into()]).unwrap();
    assert_eq!(matched.release, ["API_TOKEN"]);

    assert!(
        match_workspace_request(
            &store,
            "dev",
            &snapshot,
            &["bun".into(), "run".into(), "test".into()],
        )
        .is_err()
    );
    let mut changed = snapshot.clone();
    changed.sources[0].contents.push_str("# changed\n");
    assert!(
        match_workspace_request(&store, "dev", &changed, &["bun".into(), "test".into()],).is_err()
    );
}

#[test]
fn wire_display_fields_reject_control_characters_and_limits() {
    assert!(validate_wire_string("safe", "field").is_ok());
    assert!(validate_wire_string("evil\u{1b}[2J", "field").is_err());
    assert!(validate_wire_string(&"x".repeat(4097), "field").is_err());
    assert!(validate_wire_strings(&vec!["x".into(); 129], "argv").is_err());
}

#[tokio::test]
async fn policy_store_is_written_with_private_permissions() {
    let dir = crate::test_support::make_temp_dir("shine-broker-policy").await;
    let config = Config::new_for_test(&dir);
    let snapshot = snapshot();
    let store = policy_store(&snapshot, "dev-api");
    save_store(&config, &store).await.unwrap();
    let loaded = load_store(&config).await.unwrap();
    assert_eq!(loaded, store);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = tokio::fs::metadata(policy_path(&config))
            .await
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    tokio::fs::remove_dir_all(&dir).await.unwrap();
}

#[tokio::test]
async fn invalid_policy_document_diagnostics_omit_contents_and_preserve_storage() {
    let dir = crate::test_support::make_temp_dir("shine-broker-document").await;
    let config = Config::new_for_test(&dir);
    let path = policy_path(&config);
    for contents in [
        "version='BROKER_DOCUMENT_CANARY'\npolicies=[]\n",
        "version=1\npolicies=[]\nunknown='BROKER_DOCUMENT_CANARY' invalid\n",
    ] {
        crate::persist::atomic_write_private(&path, contents.as_bytes())
            .await
            .unwrap();
        let error = load_store(&config).await.unwrap_err();
        let text = format!("{error:#}\n{error:?}");
        assert!(!text.contains("BROKER_DOCUMENT_CANARY"), "{text}");
        assert!(
            text.contains("parsing ") && text.contains("ssh-secret-broker.toml"),
            "{text}"
        );
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), contents);
    }
    crate::persist::atomic_write_private(&path, b"version=999\npolicies=[]\n")
        .await
        .unwrap();
    assert!(
        load_store(&config)
            .await
            .unwrap_err()
            .to_string()
            .contains("unsupported SSH secret broker policy version 999")
    );
    tokio::fs::remove_dir_all(dir).await.unwrap();
}

#[tokio::test]
async fn additional_local_policy_files_are_merged_and_validated() {
    let dir = crate::test_support::make_temp_dir("shine-broker-policy-merge").await;
    let config = Config::new_for_test(&dir);
    let snapshot = snapshot();
    let extra = policy_store(&snapshot, "extra-api");
    let path = dir.join("extra.toml");
    tokio::fs::write(&path, toml::to_string(&extra).unwrap())
        .await
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .await
            .unwrap();
    }

    let merged = load_stores(&config, std::slice::from_ref(&path))
        .await
        .unwrap();
    assert_eq!(merged.policies.len(), 1);
    assert_eq!(merged.policies[0].name, "extra-api");
    tokio::fs::remove_dir_all(&dir).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn policy_store_rejects_symlink_and_broad_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = crate::test_support::make_temp_dir("shine-broker-policy-safety").await;
    let config = Config::new_for_test(&dir);
    let path = policy_path(&config);
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    let target = dir.join("real-policy.toml");
    tokio::fs::write(&target, "version = 1\n").await.unwrap();
    symlink(&target, &path).unwrap();
    assert!(
        load_store(&config)
            .await
            .unwrap_err()
            .to_string()
            .contains("symlink")
    );
    tokio::fs::remove_file(&path).await.unwrap();
    tokio::fs::write(&path, "version = 1\n").await.unwrap();
    tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
        .await
        .unwrap();
    assert!(
        load_store(&config)
            .await
            .unwrap_err()
            .to_string()
            .contains("too broad")
    );
    tokio::fs::remove_dir_all(&dir).await.unwrap();
}
