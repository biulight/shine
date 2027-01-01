//! App recovery regressions.
use super::*;

async fn read_json(host: &InMemoryHost, path: &Path) -> serde_json::Value {
    serde_json::from_slice(&host.read(path).await.unwrap()).unwrap()
}

fn plans_reload(plan: &PlanV1) -> bool {
    plan.steps
        .iter()
        .any(|s| s.resource.as_deref() == Some("hook:0") && s.action == PlanActionV1::Execute)
}

fn assert_no_target_permissions(plan: &PlanV1, rt: &CoreRuntime<InMemoryHost>, path: &Path) {
    let reviewed = review_path(rt.context(), path);
    assert!(
        !plan
            .permissions
            .required
            .iter()
            .any(|p| matches!(p, PermissionV1::Filesystem { path, .. } if *path == reviewed))
    );
}

async fn approve_and_recover_app(runtime: &CoreRuntime<InMemoryHost>, plan: &PlanV1) {
    let approval = approval_for(plan);
    runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap();
}

pub(super) async fn recover_pending_app(rt: &CoreRuntime<InMemoryHost>) {
    let plan = rt.plan_app_operation_recovery().await.unwrap();
    approve_and_recover_app(rt, &plan).await;
    assert_no_app_journal(rt).await;
}

async fn interrupt_recovery_cleanup(rt: &CoreRuntime<InMemoryHost>, journal: &Path) {
    let recovery = rt.plan_app_operation_recovery().await.unwrap();
    rt.host().fail_remove_after(journal, 0);
    rt.recover_app_operation_approved(&approval_for(&recovery))
        .await
        .unwrap_err();
}

async fn install_or_upgrade(
    rt: &CoreRuntime<InMemoryHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
) -> Result<crate::lifecycle::LifecycleResultV1> {
    match request.operation {
        LifecycleOperation::Install => {
            Ok(install_app_approved(rt, request, approval).await?.lifecycle)
        }
        LifecycleOperation::Upgrade => Ok(upgrade(rt, request, approval).await?.lifecycle),
        _ => unreachable!(),
    }
}

fn two_file_app_snapshot() -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            b"dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'a.toml'\n[[files]]\nsource = 'b.toml'\n".to_vec(),
        )
        .file("app/demo/a.toml", b"first".to_vec())
        .file("app/demo/b.toml", b"second".to_vec())
        .build()
}

#[tokio::test]
async fn upgrade_create_receipt_failure_recovers_only_the_uncommitted_copy() {
    for handoff in [false, true] {
        let rt = runtime(two_file_app_snapshot());
        let host = rt.host();
        let dir = rt.context().home_dir.join(".config/demo");
        let state = &rt.context().shine_dir;
        let first = dir.join("a.toml");
        let added = dir.join("b.toml");
        let mut files = vec![("app/demo/a.toml", first.as_path(), b"first".as_slice())];
        if handoff {
            files.push(("app/old/config.toml", &added, b"old"));
        }
        let mut manifest = seed_app_copies(&rt, &files).await;
        let mut request = app_request(LifecycleOperation::Upgrade, None);
        request.prune_stale = handoff;
        let approval = review_and_approve_app(&rt, &request).await;
        // The old owner's prune, if any, commits before the new file is created.
        host.fail_write_after(state.join("app-manifest.toml"), usize::from(handoff));
        let err = upgrade(&rt, request.clone(), &approval).await.unwrap_err();
        assert_eq!(host.read(&added).await.unwrap(), b"second");
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        manifest.remove_by_source("app/old/config.toml");
        assert_eq!(app_manifest(&rt).await, manifest);
        recover_pending_app(&rt).await;
        assert!(host.metadata(&added).await.unwrap_err().is_not_found());
        assert_eq!(host.read(&first).await.unwrap(), b"first");
        assert_eq!(app_manifest(&rt).await, manifest);
        let approval = review_and_approve_app(&rt, &request).await;
        // Only the new file's transaction needs to publish a receipt on retry.
        host.fail_write_after(state.join("app-manifest.toml"), 1);
        upgrade(&rt, request, &approval).await.unwrap();
        assert_eq!(host.read(&added).await.unwrap(), b"second");
        assert_eq!(
            app_manifest(&rt).await.find_by_dest(&added).unwrap().source,
            "app/demo/b.toml"
        );
        assert_no_app_journal(&rt).await;
    }
}

#[tokio::test]
async fn generated_handoff_recovers_only_the_uncommitted_creation() {
    let json = "install_mode='json-merge'\nmanaged_keys=['mine']\n";
    for (mode, triggered, edit) in [("", true, false), (json, true, false), (json, false, true)] {
        let bytes = br#"{"mine":"generated-value"}"#;
        let (mut rt, path, mut manifest) =
            generated_handoff(true, mode, if triggered { b"{}" } else { bytes }).await;
        if triggered {
            rt.context_mut_for_test()
                .env
                .insert("ENABLE".into(), "1".into());
        }
        let host = rt.host();
        let mut batch = app_request(LifecycleOperation::Upgrade, None);
        batch.prune_stale = true;
        let request = rt
            .installed_app_upgrade(&batch, ["a".into(), "b".into()])
            .unwrap();
        let run = async |request: AppPlanRequest| {
            let approval = review_and_approve_app(&rt, &request).await;
            if triggered {
                host.queue_successful_output(bytes);
            }
            upgrade(&rt, request, &approval).await
        };
        let state = &rt.context().shine_dir;
        host.fail_write_after(state.join("app-manifest.toml"), 1);
        let err = run(request).await.unwrap_err();
        assert_eq!(host.process_requests().len(), usize::from(triggered));
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        let journal = host
            .read(&state.join(crate::runtime::APP_OPERATION_JOURNAL_FILE))
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&journal).contains("generated-value"));
        let installed = host.read(&path).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&installed).unwrap(),
            serde_json::json!({"mine":"generated-value"})
        );
        manifest.remove_by_source("app/a/config.toml");
        assert_eq!(app_manifest(&rt).await, manifest);
        if edit {
            host.put_file(
                &path,
                br#"{"mine":"generated-value","personal":3}"#.to_vec(),
            );
        }
        recover_pending_app(&rt).await;
        assert_eq!(app_manifest(&rt).await, manifest);
        assert_eq!(host.process_requests().len(), usize::from(triggered));
        assert_eq!(
            host.read(&path.with_file_name("config.toml"))
                .await
                .unwrap(),
            b"managed"
        );
        if edit {
            assert_eq!(
                read_json(host, &path).await,
                serde_json::json!({"personal":3})
            );
            let plan = rt.plan_apps(batch).await.unwrap();
            assert!(!plan.is_ready());
            assert_plan_diagnostic(&plan, "app_destination_occupied");
            continue;
        }
        assert!(host.metadata(&path).await.unwrap_err().is_not_found());
        assert_eq!(run(batch).await.unwrap().failed, 0);
        assert_eq!(host.process_requests().len(), 2);
        let mut entry = if mode.is_empty() {
            copy_entry("app/b/data", &path, bytes)
        } else {
            json_entry("data", &path, "mine", bytes)
        };
        entry.source = "app/b/data".into();
        entry.uses_env = true;
        manifest.upsert(entry);
        assert_eq!(app_manifest(&rt).await, manifest);
        assert_eq!(host.read(&path).await.unwrap(), installed);
        assert_no_app_journal(&rt).await;
    }
}

#[tokio::test]
async fn failed_free_creation_preserves_the_last_receipt_and_pending_handoff_for_retry() {
    let rt = runtime(two_file_app_snapshot());
    let host = rt.host();
    let dir = rt.context().home_dir.join(".config/demo");
    let (old, a, b) = (dir.join("old"), dir.join("a.toml"), dir.join("b.toml"));
    let backup = crate::install::backup_path(&old);
    let mut manifest = seed_app_copies(
        &rt,
        &[
            ("app/demo/old", &old, b"mine"),
            ("app/retired/old", &b, b"theirs"),
        ],
    )
    .await;
    host.put_file(&backup, b"original".to_vec());
    manifest.entries[0].backup = Some(backup.clone());
    put_raw_app_manifest(&rt, &manifest);
    let preserved = async || {
        assert_eq!(app_manifest(&rt).await, manifest);
        assert_eq!(host.read(&old).await.unwrap(), b"mine");
        assert_eq!(host.read(&backup).await.unwrap(), b"original");
        assert_eq!(host.read(&b).await.unwrap(), b"theirs");
        assert!(host.metadata(&a).await.unwrap_err().is_not_found());
    };
    let mut request = app_request(LifecycleOperation::Upgrade, None);
    request.prune_stale = true;
    let approval = review_and_approve_app(&rt, &request).await;
    host.fail_write_after(&a, 0);
    let err = upgrade(&rt, request.clone(), &approval).await.unwrap_err();
    let message = format!("{err:#}");
    assert!(
        message.contains("shine app recover") && !message.contains("shine app install"),
        "{message}"
    );
    preserved().await;
    recover_pending_app(&rt).await;
    preserved().await;

    let approval = review_and_approve_app(&rt, &request).await;
    upgrade(&rt, request, &approval).await.unwrap();
    assert_eq!(host.read(&old).await.unwrap(), b"original");
    assert!(host.metadata(&backup).await.unwrap_err().is_not_found());
    let entries = app_manifest(&rt).await.entries;
    assert_eq!(entries.len(), 2);
    for (source, path, bytes) in [
        ("app/demo/a.toml", a, b"first".as_slice()),
        ("app/demo/b.toml", b, b"second"),
    ] {
        assert_eq!(host.read(&path).await.unwrap(), bytes);
        assert!(entries.contains(&copy_entry(source, &path, bytes)));
    }
    assert_no_app_journal(&rt).await;
}

#[tokio::test]
async fn failed_same_path_replacement_after_last_prune_requires_reinstall() {
    for failure in ["commit-marker", "journal-cleanup", "new-receipt"] {
        let rt = runtime(static_copy_app_snapshot(b"new"));
        let host = rt.host();
        let path = rt.context().home_dir.join(".config/demo/config.toml");
        let manifest = seed_app_copies(&rt, &[("app/demo/old", &path, b"old")]).await;
        let mut request = app_request(LifecycleOperation::Upgrade, None);
        request.prune_stale = true;
        let approval = review_and_approve_app(&rt, &request).await;
        let state = &rt.context().shine_dir;
        let journal = state.join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
        match failure {
            "commit-marker" => host.fail_write_after(&journal, 2),
            "journal-cleanup" => host.fail_remove_after(&journal, 0),
            _ => host.fail_write_after(state.join("app-manifest.toml"), 1),
        }
        let err = upgrade(&rt, request.clone(), &approval).await.unwrap_err();
        let message = format!("{err:#}");
        for hint in [
            "shine app recover",
            "app/demo still has no installation record after any pending recovery",
            "shine app install <category> --dry-run",
        ] {
            assert!(message.contains(hint), "{failure}: {message}");
        }
        assert_eq!(
            message.contains("App changes started for app/demo"),
            failure != "commit-marker",
            "{message}"
        );
        if failure == "new-receipt" {
            assert_eq!(host.read(&path).await.unwrap(), b"new");
        } else {
            assert!(host.metadata(&path).await.unwrap_err().is_not_found());
        }
        recover_pending_app(&rt).await;
        let retry = rt.plan_apps(request).await.unwrap();
        assert!(retry.is_ready());
        if failure == "commit-marker" {
            assert_eq!(app_manifest(&rt).await, manifest);
            assert_eq!(host.read(&path).await.unwrap(), b"old");
            assert!(!retry.is_converged_upgrade());
        } else {
            assert!(host.metadata(&path).await.unwrap_err().is_not_found());
            assert!(app_manifest(&rt).await.entries.is_empty());
            assert!(retry.is_converged_upgrade());
        }
    }
}

#[tokio::test]
async fn added_json_commits_before_the_next_copy_and_recovers_at_its_own_receipt() {
    let source = br#"{"managed":1}"#;
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"dest='~/demo'\n[[files]]\nsource='keep'\n[[files]]\nsource='a.json'\ninstall_mode='json-merge'\nmanaged_keys=['managed']\n[[files]]\nsource='b'\n".to_vec())
        .file("app/demo/keep", b"keep".to_vec())
        .file("app/demo/a.json", source.to_vec())
        .file("app/demo/b", b"next".to_vec())
        .build();
    let donors = [None, Some(br#"{"old":1}"#.as_slice()), Some(b"plain text")];
    for (donor, fail_receipt) in donors.into_iter().flat_map(|d| [(d, true), (d, false)]) {
        let rt = runtime(snapshot.clone());
        let host = rt.host();
        let dir = rt.context().home_dir.join("demo");
        let (keep, json, copy) = (dir.join("keep"), dir.join("a.json"), dir.join("b"));
        let mut files = vec![("app/demo/keep", keep.as_path(), b"keep".as_slice())];
        let handoff = donor.is_some();
        if let Some(bytes) = donor {
            files.push(("app/old/config.toml", &json, bytes));
        }
        let mut manifest = seed_app_copies(&rt, &files).await;
        let mut request = app_request(LifecycleOperation::Upgrade, None);
        request.prune_stale = handoff;
        let approval = review_and_approve_app(&rt, &request).await;
        let cause = if fail_receipt {
            let receipt = rt.context().shine_dir.join("app-manifest.toml");
            host.fail_write_after(receipt, usize::from(handoff));
            "failed to write app manifest"
        } else {
            host.fail_write_after(&copy, 0);
            "failed to create managed App file"
        };
        let err = upgrade(&rt, request.clone(), &approval).await.unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains(cause) && message.contains("shine app recover"),
            "{message}"
        );
        let installed = host.read(&json).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&installed).unwrap();
        assert_eq!(value, serde_json::json!({"managed":1}));
        manifest.remove_by_source("app/old/config.toml");
        let entry = json_entry("a.json", &json, "managed", source);
        let edited = br#"{"managed":1,"personal":2}"#;
        if !fail_receipt {
            manifest.upsert(entry.clone());
            host.put_file(&json, edited.to_vec());
        }
        assert_eq!(app_manifest(&rt).await, manifest);
        recover_pending_app(&rt).await;
        assert_eq!(app_manifest(&rt).await, manifest);
        assert!(host.metadata(&copy).await.unwrap_err().is_not_found());
        if fail_receipt {
            assert!(host.metadata(&json).await.unwrap_err().is_not_found());
        } else {
            assert_eq!(host.read(&json).await.unwrap(), edited);
        }
        let approval = review_and_approve_app(&rt, &request).await;
        upgrade(&rt, request, &approval).await.unwrap();
        manifest.upsert(entry);
        manifest.upsert(copy_entry("app/demo/b", &copy, b"next"));
        assert_eq!(app_manifest(&rt).await, manifest);
        assert_eq!(host.read(&copy).await.unwrap(), b"next");
        let expected = if fail_receipt { &installed[..] } else { edited };
        assert_eq!(host.read(&json).await.unwrap(), expected);
        assert_no_app_journal(&rt).await;
    }
}

#[tokio::test]
async fn early_admin_json_failure_only_suppresses_its_own_category_hook() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"metadata_schema_version=2\ndest='~/demo'\npost_install={command='partial'}\npost_upgrade={command='partial'}\n[permissions]\nschema_version=1\ncommands=['partial']\nadministrator=true\n[[files]]\nsource='keep'\n[[files]]\nsource='a.json'\ninstall_mode='json-merge'\nmanaged_keys=['mine']\nrequires_admin=true\n[[files]]\nsource='b'\n".to_vec())
        .file("app/demo/keep", b"keep".to_vec())
        .file("app/demo/a.json", br#"{"mine":3}"#.to_vec())
        .file("app/demo/b", b"new".to_vec())
        .file("app/other/shine.toml", b"metadata_schema_version=2\ndest='~/other'\npost_install={command='ready'}\npost_upgrade={command='ready'}\n[permissions]\nschema_version=1\ncommands=['ready']\n[[files]]\nsource='keep'\n".to_vec())
        .file("app/other/keep", b"updated".to_vec())
        .build();
    for op in [LifecycleOperation::Upgrade, LifecycleOperation::Install] {
        let rt = runtime(snapshot.clone());
        let home = &rt.context().home_dir;
        seed_app_copies(
            &rt,
            &[
                ("app/demo/keep", &home.join("demo/keep"), b"keep"),
                ("app/other/keep", &home.join("other/keep"), b"old"),
            ],
        )
        .await;
        let request = app_request(op, None);
        let approval = review_and_approve_app(&rt, &request).await;
        rt.host().fail_write_after(home.join("demo/a.json"), 0);
        rt.host().queue_successful_output(b"");
        if op == LifecycleOperation::Install {
            let report = install_app_approved(&rt, request, &approval).await.unwrap();
            assert_eq!(report.lifecycle.summary().failed, 1);
        } else {
            let report = upgrade(&rt, request, &approval).await.unwrap();
            assert_eq!(report.failed, 1);
            assert_eq!(report.updated_categories, ["demo", "other"]);
        }
        assert_eq!(rt.host().read(&home.join("demo/b")).await.unwrap(), b"new");
        assert_eq!(app_manifest(&rt).await.entries.len(), 3);
        assert!(matches!(&rt.host().process_requests()[..], [p] if p.program == "ready"));
    }
}

#[tokio::test]
async fn new_admin_json_reports_direct_write_and_receipt_failures_without_a_journal() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"metadata_schema_version=2\ndest='~/demo'\npost_upgrade={command='reload'}\n[permissions]\nschema_version=1\ncommands=['reload']\nadministrator=true\n[[files]]\nsource='keep'\n[[files]]\nsource='extra.json'\ninstall_mode='json-merge'\nmanaged_keys=['mine']\nrequires_admin=true\n".to_vec())
        .file("app/demo/keep", b"keep".to_vec())
        .file("app/demo/extra.json", br#"{"mine":3}"#.to_vec())
        .build();
    let rt = runtime(snapshot);
    let dir = rt.context().home_dir.join("demo");
    let path = dir.join("extra.json");
    let manifest = seed_app_copies(&rt, &[("app/demo/keep", &dir.join("keep"), b"keep")]).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let run = async || {
        let approval = review_and_approve_app(&rt, &request).await;
        upgrade(&rt, request.clone(), &approval).await
    };
    rt.host().fail_write_after(&path, 0);
    let report = run().await.unwrap();
    assert_eq!(report.failed, 1);
    assert!(report.updated_categories.is_empty());
    let write = report
        .files
        .iter()
        .find_map(|f| f.error.as_deref())
        .unwrap();
    assert!(write.contains("writing merged App JSON"), "{write}");
    assert!(rt.host().metadata(&path).await.unwrap_err().is_not_found());
    assert_eq!(app_manifest(&rt).await, manifest);
    assert_no_app_journal(&rt).await;
    // Enter the file phase just after a Secret commit in the same category.
    let prepared = rt.plan_apps_with_scope(request.clone()).await.unwrap();
    let approval = approval_for(&prepared.plan);
    rt.host().fail_write_after(&path, 0);
    let err = rt
        .upgrade_apps(
            Default::default(),
            &prepared,
            &approval,
            crate::runtime::app::AppActions {
                files: vec![],
                changed: BTreeSet::from(["demo".into()]),
            },
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap_err();
    let message = format!("{err:#}");
    for hint in [
        "App changes started for app/demo",
        "writing merged App JSON",
        "post-upgrade hooks did not run",
    ] {
        assert!(message.contains(hint), "{message}");
    }
    assert!(!message.contains("shine app recover"));
    assert!(rt.host().process_requests().is_empty());
    assert_eq!(app_manifest(&rt).await, manifest);
    assert_no_app_journal(&rt).await;

    rt.host()
        .fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 0);
    let error = run().await.unwrap_err();
    let saved = format!("{error:#}");
    assert!(
        saved.contains("written but its installation record")
            && saved.contains("failed to write app manifest"),
        "{saved}"
    );
    for message in [write, &saved] {
        assert!(
            message.contains("extra.json")
                && message.contains("shine app install <category> --dry-run"),
            "{message}"
        );
        assert!(
            !message.contains("shine app recover") && !message.contains("App changes started"),
            "{message}"
        );
    }
    assert_eq!(
        read_json(rt.host(), &path).await,
        serde_json::json!({"mine":3})
    );
    assert_eq!(app_manifest(&rt).await, manifest);
    assert_no_app_journal(&rt).await;
    let retry = rt.plan_apps(request).await.unwrap();
    assert!(!retry.is_ready());
    assert_plan_diagnostic(&retry, "app_destination_occupied");
}

#[tokio::test]
async fn install_and_filtered_upgrade_report_committed_changes_on_interruption() {
    let next = br#"{"x":1}"#;
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/first/shine.toml", b"metadata_schema_version=2\ndest='~/first'\npost_install={command='reload'}\npost_upgrade={command='reload'}\n[permissions]\nschema_version=1\ncommands=['reload']\n[[files]]\nsource='config.toml'\nrestart_hint='Restart first'\n".to_vec())
        .file("app/first/config.toml", next.to_vec())
        .file("app/second/shine.toml", b"dest='~/second'\n[[files]]\nsource='config.toml'\n".to_vec())
        .file("app/second/config.toml", b"updated".to_vec())
        .build();
    let check = async |install, cleanup, receipt_only| {
        let runtime = runtime(snapshot.clone());
        let host = runtime.host();
        let home = &runtime.context().home_dir;
        let state = &runtime.context().shine_dir;
        let first = home.join("first/config.toml");
        let second = home.join("second/config.toml");
        let mut manifest = seed_app_copies(
            &runtime,
            &[
                ("app/first/config.toml", &first, b"old"),
                ("app/second/config.toml", &second, b"old"),
            ],
        )
        .await;
        if receipt_only {
            host.put_file(&first, next.to_vec());
            manifest.entries[0] = AppEntry {
                source: "app/first/config.toml".into(),
                ..json_entry("config.toml", &first, "x", next)
            };
            put_raw_app_manifest(&runtime, &manifest);
        }
        let batch = app_request(LifecycleOperation::Upgrade, None);
        let selected = if install {
            app_request(LifecycleOperation::Install, None)
        } else {
            runtime
                .installed_app_upgrade(&batch, ["first".into(), "second".into()])
                .unwrap()
        };
        let plan = runtime.plan_apps(selected.clone()).await.unwrap();
        assert!(
            plan.steps
                .iter()
                .any(|step| step.action == PlanActionV1::Execute
                    && step.target == "app/first"
                    && step.resource.as_deref() == Some("hook:0"))
        );
        let approval = approval_for(&plan);
        if cleanup {
            host.fail_remove_after(state.join(crate::runtime::APP_OPERATION_JOURNAL_FILE), 0);
        } else {
            host.fail_write_after(state.join("app-manifest.toml"), 1);
        }
        let apply = async |approval: &PlanApprovalV1| {
            install_or_upgrade(&runtime, selected.clone(), approval).await
        };
        let failure = apply(&approval).await.unwrap_err();
        let message = format!("{failure:#}");
        for expected in [
            "app/first",
            "Completed changes remain in place",
            if install {
                "post-install"
            } else {
                "post-upgrade"
            },
            "shine app recover",
        ] {
            assert!(message.contains(expected), "{message}");
        }
        assert_eq!(
            message.contains("Restart first"),
            !receipt_only,
            "{message}"
        );
        let committed = copy_entry("app/first/config.toml", &first, next);
        if receipt_only {
            manifest.entries[0] = committed;
        } else {
            manifest.upsert(committed);
        }
        assert_eq!(app_manifest(&runtime).await, manifest);
        recover_pending_app(&runtime).await;
        assert_eq!(host.read(&first).await.unwrap(), next);
        assert_eq!(host.read(&second).await.unwrap(), b"old");
        assert_eq!(app_manifest(&runtime).await, manifest);
        let approval = review_and_approve_app(&runtime, &selected).await;
        apply(&approval).await.unwrap();
        assert_eq!(host.read(&second).await.unwrap(), b"updated");
        assert_no_app_journal(&runtime).await;
        assert!(
            !host
                .operations()
                .iter()
                .any(|op| matches!(op, HostOperation::Run { .. }))
        );
    };
    for install in [false, true] {
        check(install, false, false).await;
        check(install, true, false).await;
        check(install, false, true).await;
    }
}

#[tokio::test]
async fn second_install_receipt_failure_recovers_only_the_uncommitted_file() {
    let runtime = runtime(two_file_app_snapshot());
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    let first = runtime.context().home_dir.join(".config/demo/a.toml");
    let second = runtime.context().home_dir.join(".config/demo/b.toml");
    let manifest_path = runtime.context().shine_dir.join("app-manifest.toml");
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
    runtime.host().fail_write_after(&manifest_path, 1);
    assert!(
        install_app_approved(&runtime, request.clone(), &approval)
            .await
            .is_err()
    );
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.find_by_dest(&first).is_some());
    assert!(manifest.find_by_dest(&second).is_none());
    assert_eq!(runtime.host().read(&first).await.unwrap(), b"first");
    assert_eq!(runtime.host().read(&second).await.unwrap(), b"second");

    let interrupted = runtime.host().read(&journal).await.unwrap();
    let since = runtime.host().operations().len();
    assert!(
        install_app_approved(&runtime, request.clone(), &approval)
            .await
            .is_err()
    );
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_eq!(runtime.host().read(&journal).await.unwrap(), interrupted);

    let recovery = runtime.plan_app_operation_recovery().await.unwrap();
    let previous_approval = approval_for(&recovery);
    let legacy = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"dest='~/.config/demo'\npost_install={script='hook.ts',env=['TOKEN']}\n[permissions]\nschema_version=1\n[[files]]\nsource='a.toml'\n[[files]]\nsource='b.toml'\n".to_vec())
        .file("app/demo/a.toml", b"first".to_vec())
        .file("app/demo/b.toml", b"second".to_vec())
        .file("app/demo/hook.ts", b"console.log('hook')".to_vec())
        .build();
    let recovery_runtime =
        CoreRuntime::new(runtime.host().clone(), runtime.context().clone(), legacy);
    assert!(recovery_runtime.app_categories(Some("demo")).is_err());
    let recovery = recovery_runtime
        .plan_app_operation_recovery()
        .await
        .unwrap();
    assert!(previous_approval.validate(&recovery).is_err());
    approve_and_recover_app(&recovery_runtime, &recovery).await;
    assert_eq!(runtime.host().read(&first).await.unwrap(), b"first");
    assert!(runtime.host().read(&second).await.is_err());
    assert!(runtime.host().read(&journal).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(manifest.entries.len(), 1);
    assert!(manifest.find_by_dest(&first).is_some());

    let retry = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(approval.validate(&retry).is_err());
    let retry_approval = approval_for(&retry);
    let report = install_app_approved(&runtime, request, &retry_approval)
        .await
        .unwrap();
    assert!(
        report.files.iter().any(|file| file.destination == first
            && file.action == crate::runtime::AppFileAction::Unchanged)
    );
    assert!(report.files.iter().any(|file| file.destination == second
        && file.action == crate::runtime::AppFileAction::Installed));
    let manifest = app_manifest(&runtime).await;
    assert_eq!(manifest.entries.len(), 2);
    assert_eq!(runtime.host().read(&first).await.unwrap(), b"first");
    assert_eq!(runtime.host().read(&second).await.unwrap(), b"second");
    assert!(runtime.host().read(&journal).await.is_err());
}

#[tokio::test]
async fn second_removal_receipt_failure_preserves_the_first_committed_removal() {
    let runtime = runtime(two_file_app_snapshot());
    let mut request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    install_app_approved(&runtime, request.clone(), &approval)
        .await
        .unwrap();
    request.operation = LifecycleOperation::Uninstall;
    let approval = review_and_approve_app(&runtime, &request).await;
    let first = runtime.context().home_dir.join(".config/demo/a.toml");
    let second = runtime.context().home_dir.join(".config/demo/b.toml");
    let manifest_path = runtime.context().shine_dir.join("app-manifest.toml");
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
    runtime.host().fail_write_after(&manifest_path, 1);
    assert!(
        runtime
            .uninstall_apps_approved(
                request.clone(),
                &approval,
                &mut crate::runtime::NullObserver,
                &mut Interaction
            )
            .await
            .is_err()
    );
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.find_by_dest(&first).is_none());
    assert!(manifest.find_by_dest(&second).is_some());
    assert!(runtime.host().read(&first).await.is_err());
    assert!(runtime.host().read(&second).await.is_err());
    assert!(
        runtime
            .host()
            .read(&crate::action::managed_file_rollback_path(&first))
            .await
            .is_err()
    );
    assert_eq!(
        runtime
            .host()
            .read(&crate::action::managed_file_rollback_path(&second))
            .await
            .unwrap(),
        b"second"
    );

    let interrupted = runtime.host().read(&journal).await.unwrap();
    let since = runtime.host().operations().len();
    assert!(
        runtime
            .uninstall_apps_approved(
                request.clone(),
                &approval,
                &mut crate::runtime::NullObserver,
                &mut Interaction
            )
            .await
            .is_err()
    );
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_eq!(runtime.host().read(&journal).await.unwrap(), interrupted);
    recover_pending_app(&runtime).await;
    assert!(runtime.host().read(&first).await.is_err());
    assert_eq!(runtime.host().read(&second).await.unwrap(), b"second");
    assert!(
        runtime
            .host()
            .read(&crate::action::managed_file_rollback_path(&second))
            .await
            .is_err()
    );
    assert!(runtime.host().read(&journal).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(manifest.entries.len(), 1);
    assert!(manifest.find_by_dest(&second).is_some());

    let retry = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(approval.validate(&retry).is_err());
    let retry_approval = approval_for(&retry);
    runtime
        .uninstall_apps_approved(
            request,
            &retry_approval,
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.entries.is_empty());
    assert!(runtime.host().read(&first).await.is_err());
    assert!(runtime.host().read(&second).await.is_err());
    assert!(runtime.host().read(&journal).await.is_err());
}

fn json_relocation_fixture() -> (CoreRuntime<InMemoryHost>, PathBuf, PathBuf) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo-next'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'settings.json'\ninstall_mode = 'json-merge'\nmanaged_keys = ['proxy']\n".to_vec(),
            )
            .file("app/demo/settings.json", br#"{"proxy":"next"}"#.to_vec())
            .build();
    let runtime = runtime(snapshot);
    let previous = runtime
        .context()
        .home_dir
        .join(".config/demo-old/settings.json");
    let desired = runtime
        .context()
        .home_dir
        .join(".config/demo-next/settings.json");
    (runtime, previous, desired)
}

#[tokio::test]
async fn interrupted_json_key_choice_restores_only_the_reviewed_subset_and_can_retry() {
    for (adopt, generated) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut metadata = "dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'settings.json'\ninstall_mode='json-merge'\nmanaged_keys=['proxy','size']\n".to_owned();
        if generated {
            metadata.push_str("generator={script='generate.sh',when_env='DISABLED',env=[{source='DISABLED',sensitivity='plain'}]}\n");
        }
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/demo/shine.toml", metadata.into_bytes())
            .file("app/demo/generate.sh", b"# fallback only".to_vec())
            .file(
                "app/demo/settings.json",
                br#"{"proxy":"next","size":14}"#.to_vec(),
            )
            .build();
        let runtime = runtime(snapshot);
        let destination = runtime
            .context()
            .home_dir
            .join(".config/demo/settings.json");
        let current = br#"{"proxy":"previous","size":18}"#;
        runtime.host().put_file(&destination, current.to_vec());
        save_previous_json_receipt(&runtime, &destination).await;
        let mut request = app_request(LifecycleOperation::Upgrade, Some("demo"));
        let keep = review_and_approve_app(&runtime, &request).await;
        if adopt {
            request.adopt_json_keys.insert((
                "app/demo".into(),
                "settings.json".into(),
                "size".into(),
            ));
        }
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        assert_eq!(keep.validate(&plan).is_err(), adopt);
        let approval = approval_for(&plan);
        let receipt = runtime.context().shine_dir.join("app-manifest.toml");
        runtime.host().fail_write_after(&receipt, 0);
        assert!(upgrade(&runtime, request.clone(), &approval).await.is_err());
        let edited =
            serde_json::json!({"proxy":"next","size":if adopt {14} else {21},"other":"personal"});
        runtime
            .host()
            .put_file(&destination, serde_json::to_vec(&edited).unwrap());
        let recovery = runtime.plan_app_operation_recovery().await.unwrap();
        assert!(recovery.is_ready());
        approve_and_recover_app(&runtime, &recovery).await;
        assert_eq!(
            read_json(runtime.host(), &destination).await,
            serde_json::json!({"proxy":"previous","size":if adopt {18} else {21},"other":"personal"})
        );
        let retry = runtime.plan_apps(request.clone()).await.unwrap();
        assert!(approval.validate(&retry).is_err());
        let retry_approval = approval_for(&retry);
        upgrade(&runtime, request, &retry_approval).await.unwrap();
        assert_eq!(
            read_json(runtime.host(), &destination).await,
            serde_json::json!({"proxy":"next","size":if adopt {14} else {21},"other":"personal"})
        );
        if generated && !adopt {
            let repeat = runtime
                .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
                .await
                .unwrap();
            assert!(repeat.steps.iter().any(|step| {
                step.resource.as_deref() == Some("settings.json")
                    && step.action == PlanActionV1::None
                    && step
                        .json_keys
                        .as_ref()
                        .is_some_and(|keys| keys.personal.contains("size"))
            }));
            assert!(repeat.code_boundaries.is_empty());
        }
    }
}

#[tokio::test]
async fn missing_json_relocation_source_recovers_to_the_previous_receipt() {
    let (runtime, previous, desired) = json_relocation_fixture();
    let rollback = crate::action::managed_file_rollback_path(&previous);
    save_previous_json_receipt(&runtime, &previous).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = approval_for(&plan);
    let actions = runtime
        .approved_app_file_action_irs(&request, &plan, &approval)
        .await
        .unwrap();
    assert!(matches!(
        actions.as_slice(),
        [ir] if matches!(
            ir.actions.as_slice(),
            [action] if matches!(
                action.kind,
                crate::action::ActionKindV1::RelocateManagedJson {
                    previous_present: false,
                    previous_original_hash: None,
                    ..
                }
            )
        )
    ));

    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);
    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert!(runtime.host().read(&previous).await.is_err());
    assert_eq!(
        read_json(runtime.host(), &desired).await,
        serde_json::json!({"proxy": "next"})
    );
    assert!(runtime.host().read(&rollback).await.is_err());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    assert_plan_diagnostic(&recovery_plan, "app_recovery_restore_json_relocation");
    frontend_recover(
        &runtime,
        crate::frontend::ReviewRequest::AppRecovery,
        &recovery_plan,
    )
    .await;
    assert!(runtime.host().read(&previous).await.is_err());
    assert!(runtime.host().read(&desired).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/settings.json")
            .unwrap()
            .destination,
        previous
    );
}

#[tokio::test]
async fn json_relocation_receipt_failure_restores_only_owned_keys_on_both_sides() {
    let (runtime, previous, desired) = json_relocation_fixture();
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime.host().put_file(
        &previous,
        br#"{"proxy":"previous","theme":"light"}"#.to_vec(),
    );
    save_previous_json_receipt(&runtime, &previous).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);
    assert!(upgrade(&runtime, request, &approval).await.is_err());
    crate::runtime::tests::assert_json_autosave_requires_review(
        &runtime,
        &previous,
        br#"{"theme":"dark","zoom":2}"#,
    )
    .await;
    crate::runtime::tests::assert_json_autosave_requires_review(
        &runtime,
        &desired,
        br#"{"proxy":"next","font":"large"}"#,
    )
    .await;

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    assert_plan_diagnostic(&recovery_plan, "app_recovery_restore_json_relocation");
    crate::runtime::tests::assert_json_journal_cleanup_retry(&runtime, &recovery_plan, &previous)
        .await;
    let previous_json: serde_json::Value = read_json(runtime.host(), &previous).await;
    let desired_json: serde_json::Value = read_json(runtime.host(), &desired).await;
    assert_eq!(
        previous_json,
        serde_json::json!({"proxy": "previous", "theme": "blue", "zoom": 2})
    );
    assert_eq!(desired_json, serde_json::json!({"font": "large"}));
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn committed_json_relocation_cleanup_preserves_user_owned_values_on_both_sides() {
    let (runtime, previous, desired) = json_relocation_fixture();
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime.host().put_file(
        &previous,
        br#"{"proxy":"previous","theme":"light"}"#.to_vec(),
    );
    save_previous_json_receipt(&runtime, &previous).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime.host().fail_remove_after(&rollback, 0);
    assert!(upgrade(&runtime, request, &approval).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/settings.json")
            .unwrap()
            .destination,
        desired
    );
    runtime.host().put_file(
        &previous,
        br#"{"proxy":"user-owned","theme":"dark"}"#.to_vec(),
    );
    runtime
        .host()
        .put_file(&desired, br#"{"proxy":"next","font":"large"}"#.to_vec());

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    assert_plan_diagnostic(
        &recovery_plan,
        "app_recovery_remove_committed_json_relocation_rollback",
    );
    approve_and_recover_app(&runtime, &recovery_plan).await;
    assert_file_bytes!(
        runtime.host(),
        &previous,
        br#"{"proxy":"user-owned","theme":"dark"}"#
    );
    assert_file_bytes!(
        runtime.host(),
        &desired,
        br#"{"proxy":"next","font":"large"}"#
    );
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn app_relocation_recovery_after_receipt_commit_cleans_only_rollback() {
    let (runtime, previous, desired) = static_relocation_fixture();
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime
        .host()
        .put_file(&previous, b"previous-managed".to_vec());
    save_previous_copy_receipt(&runtime, &previous, None, false).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime.host().fail_remove_after(&rollback, 0);

    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert!(runtime.host().read(&previous).await.is_err());
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");
    assert_file_bytes!(runtime.host(), &rollback, b"previous-managed");
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/config.toml")
            .unwrap()
            .destination,
        desired
    );

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::App, true).await;
    assert!(recovery_plan.is_ready());
    assert_plan_diagnostic(
        &recovery_plan,
        "app_recovery_remove_committed_relocation_rollback",
    );
    approve_and_recover_app(&runtime, &recovery_plan).await;
    assert!(runtime.host().read(&previous).await.is_err());
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn app_relocation_receipt_failure_recovers_previous_file_and_backup() {
    let (runtime, previous, desired) = static_relocation_fixture();
    let backup = crate::install::backup_path(&previous);
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime
        .host()
        .put_file(&previous, b"previous-managed".to_vec());
    runtime.host().put_file(&backup, b"user-original".to_vec());
    save_previous_copy_receipt(&runtime, &previous, Some(backup.clone()), false).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);

    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert_file_bytes!(runtime.host(), &previous, b"user-original");
    assert!(runtime.host().read(&backup).await.is_err());
    assert_file_bytes!(runtime.host(), &rollback, b"previous-managed");
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    approve_and_recover_app(&runtime, &recovery_plan).await;
    assert_file_bytes!(runtime.host(), &previous, b"previous-managed");
    assert_file_bytes!(runtime.host(), &backup, b"user-original");
    assert!(runtime.host().read(&desired).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn app_relocation_recovers_created_destination_when_previous_file_was_missing() {
    let (runtime, previous, desired) = static_relocation_fixture();
    save_previous_copy_receipt(&runtime, &previous, None, false).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);

    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");
    recover_pending_app(&runtime).await;
    assert!(runtime.host().read(&previous).await.is_err());
    assert!(runtime.host().read(&desired).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/config.toml")
            .unwrap()
            .destination,
        previous
    );
}

#[tokio::test]
async fn app_install_receipt_failure_leaves_journal_for_explicit_recovery() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    let manifest_path = runtime.context().shine_dir.join("app-manifest.toml");
    runtime.host().fail_write_after(&manifest_path, 0);

    let error = install_app_approved(&runtime, request.clone(), &approval)
        .await
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("failed to write app manifest") && message.contains("shine app recover"),
        "{message}"
    );
    assert!(
        runtime
            .host()
            .read(&runtime.context().home_dir.join(".config/demo/config.toml"))
            .await
            .is_ok()
    );
    assert!(
        runtime
            .host()
            .read(
                &runtime
                    .context()
                    .shine_dir
                    .join(crate::runtime::APP_OPERATION_JOURNAL_FILE)
            )
            .await
            .is_ok()
    );
    assert!(runtime.host().read(&manifest_path).await.is_err());

    let blocked = runtime.plan_apps(request).await.unwrap();
    assert!(!blocked.is_ready());
    assert!(blocked.steps.iter().any(|step| {
        step.diagnostic_codes
            .contains(&"app_recovery_required".to_string())
            && step.action == PlanActionV1::Blocked
    }));
}

#[tokio::test]
async fn backup_install_receipt_failure_recovers_the_original_file() {
    let (runtime, destination, backup) = app_backup_fixture();
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);

    assert!(
        install_app_approved(&runtime, request, &approval)
            .await
            .is_err()
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"desired");
    assert_file_bytes!(runtime.host(), &backup, b"user-original");

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_frontend_journal(&runtime, crate::frontend::CapabilityKindV1::App, true).await;
    let redirect = runtime.context().shine_dir.join("overlay");
    let parent = destination.parent().unwrap();
    runtime.host().create_dir_all(&redirect).await.unwrap();
    runtime.host().symlink(&redirect, parent).await.unwrap();
    let start = runtime.host().operations().len();
    let stale = approval_for(&recovery_plan);
    assert!(
        runtime
            .recover_app_operation_approved(&stale)
            .await
            .is_err()
    );
    assert!(
        runtime.host().operations()[start..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    assert_file_bytes!(runtime.host(), &backup, b"user-original");
    runtime.host().remove_file(parent).await.unwrap();
    runtime.host().create_dir_all(parent).await.unwrap();
    approve_and_recover_app(&runtime, &recovery_plan).await;
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert!(runtime.host().read(&backup).await.is_err());
}

async fn prepare_rendered_shell_uninstall()
-> (CoreRuntime<InMemoryHost>, ShellPlanRequest, PlanApprovalV1) {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho rendered\n"));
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
    let approval = approval_for(&plan);
    (runtime, request, approval)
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
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell receipt removal should fail");
    assert!(runtime.host().metadata(&rendered).await.is_err());
    assert!(runtime.host().metadata(&rollback).await.is_ok());
    assert!(runtime.host().metadata(&cache).await.is_err());
    assert!(runtime.host().metadata(&cache_rollback).await.is_ok());

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_rendered_file");
    let approval = approval_for(&recovery);
    runtime
        .recover_shell_operation_approved(&approval)
        .await
        .unwrap();
    assert_file_bytes!(runtime.host(), &rendered, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert_file_bytes!(runtime.host(), &cache, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&cache_rollback).await.is_err());
    assert!(
        ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap()
            .find("shell/demo/demo")
            .is_some()
    );
}

#[tokio::test]
async fn rendered_uninstall_recovery_blocks_modified_rollback() {
    let (runtime, request, approval) = prepare_rendered_shell_uninstall().await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("shell-manifest.toml"), 0);
    runtime
        .uninstall_shells_approved(request, &approval)
        .await
        .err()
        .expect("Shell receipt removal should fail");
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
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::SHELL_OPERATION_JOURNAL_FILE);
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
    assert!(
        ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap()
            .find("shell/demo/demo")
            .is_none()
    );

    let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
    assert!(recovery.is_ready());
    assert_plan_diagnostic(&recovery, "shell_recovery_restore_removed_rendered_file");
    let approval = approval_for(&recovery);
    runtime
        .recover_shell_operation_approved(&approval)
        .await
        .unwrap();
    assert_file_bytes!(runtime.host(), &rendered, b"#!/bin/sh\necho rendered\n");
    assert!(runtime.host().metadata(&rollback).await.is_err());
    assert!(
        ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap()
            .find("shell/demo/demo")
            .is_some()
    );
}

#[tokio::test]
async fn app_upgrade_prune_receipt_failure_recovers_stale_static_copy() {
    let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let (destination, _) = seed_static_copy_app(&runtime, b"managed", None).await;
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = AppPlanRequest {
        prune_stale: true,
        ..app_request(LifecycleOperation::Upgrade, None)
    };
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .fail_write_after(runtime.context().shine_dir.join("app-manifest.toml"), 0);

    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert!(runtime.host().read(&destination).await.is_err());
    assert_eq!(runtime.host().read(&rollback).await.unwrap(), b"managed");

    let recovery_plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(recovery_plan.is_ready());
    approve_and_recover_app(&runtime, &recovery_plan).await;
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert_eq!(manifest.entries.len(), 1);
}

#[tokio::test]
async fn generated_json_rejects_invalid_target_before_execution_and_isolates_invalid_output() {
    use LifecycleOperation::{Install, Upgrade};
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml",b"metadata_schema_version=2\ndest='~/demo'\npost_install={command='reload'}\npost_upgrade={command='reload'}\n[permissions]\nschema_version=1\ncommands=['reload']\n[[files]]\nsource='a'\n[[files]]\nsource='config'\ninstall_mode='json-merge'\nmanaged_keys=['managed']\ngenerator={script='gen.sh',when_env='ENABLE',auto=true,env=[{source='ENABLE',sensitivity='plain'}]}\n[[files]]\nsource='z'\n".to_vec())
        .file("app/demo/config",br#"{"managed":2}"#.to_vec())
        .file("app/demo/gen.sh",b"exit 1".to_vec())
        .file("app/demo/a",b"one".to_vec()).file("app/demo/z",b"two".to_vec()).build();
    let mut rt = runtime(snapshot);
    let dir = rt.context().home_dir.join("demo");
    let path = dir.join("config");
    rt.host().put_file(&path, b"not json".to_vec());
    for enabled in [false, true] {
        if enabled {
            rt.context_mut_for_test()
                .env
                .insert("ENABLE".into(), "1".into());
        }
        let since = rt.host().operations().len();
        let plan = rt
            .plan_apps(app_request(Install, Some("demo")))
            .await
            .unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "app_json_destination_invalid");
        assert_only_reads_and_locks(&rt.host().operations()[since..]);
    }
    let host = rt.host();
    let original = br#"{"managed":1}"#;
    for op in [Upgrade, Install] {
        let mut old = seed_app_copies(
            &rt,
            &[
                ("app/demo/a", &dir.join("a"), b"old"),
                ("app/demo/z", &dir.join("z"), b"old"),
            ],
        )
        .await;
        old.entries.insert(1, update_entry(true, &path, original));
        put_raw_app_manifest(&rt, &old);
        host.put_file(&path, original.to_vec());
        let req = app_request(op, Some("demo"));
        let approval = review_and_approve_app(&rt, &req).await;
        let before = host.process_requests().len();
        host.queue_successful_output(b"not JSON");
        let result = install_or_upgrade(&rt, req, &approval).await.unwrap();
        assert_eq!(result.summary().failed, 1);
        assert_eq!(host.process_requests().len(), before + 1);
        assert_eq!(host.read(&path).await.unwrap(), original);
        assert_eq!(host.read(&dir.join("a")).await.unwrap(), b"one");
        assert_eq!(host.read(&dir.join("z")).await.unwrap(), b"two");
        assert_no_app_journal(&rt).await;
    }
}

fn update_runtime(json: bool, generated: bool, next: &[u8]) -> CoreRuntime<InMemoryHost> {
    update_runtime_with_keys(
        if json { &["managed"] } else { &[] },
        generated,
        next,
        false,
    )
}

fn update_runtime_with_keys(
    keys: &[&str],
    generated: bool,
    next: &[u8],
    reload: bool,
) -> CoreRuntime<InMemoryHost> {
    let mut metadata = "metadata_schema_version = 2\ndest = '~/.config/demo'\n".to_owned();
    if reload {
        metadata.push_str("post_install={command='reload'}\npost_upgrade={command='reload'}\npermissions.commands=['reload']\n");
    }
    metadata.push_str("permissions.schema_version=1\n[[files]]\nsource='config'\n");
    if !keys.is_empty() {
        metadata.push_str(&format!(
            "install_mode = 'json-merge'\nmanaged_keys = {keys:?}\n"
        ));
    }
    let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
    if generated {
        metadata.push_str("generator={script='gen.sh',when_env='ENABLE',auto=true,env=[{source='ENABLE',sensitivity='plain'}]}\n");
        builder = builder.file("app/demo/gen.sh", b"#!/bin/sh\nexit 7".to_vec());
    }
    let mut rt = runtime(
        builder
            .file("app/demo/shine.toml", metadata.into_bytes())
            .file("app/demo/config", next.to_vec())
            .build(),
    );
    if generated {
        rt.context_mut_for_test()
            .env
            .insert("ENABLE".into(), "1".into());
    }
    rt
}

fn update_entry(json: bool, path: &Path, bytes: &[u8]) -> AppEntry {
    if json {
        json_entry("config", path, "managed", bytes)
    } else {
        copy_entry("app/demo/config", path, bytes)
    }
}

async fn json_fallback(
    previous: &AppManifest,
    live: &[u8],
    keys: &[&str],
    source: &[u8],
    request: AppPlanRequest,
) -> (AppManifest, Vec<u8>) {
    let mut rt = update_runtime_with_keys(keys, true, source, false);
    rt.context_mut_for_test().env.clear();
    let path = &previous.entries[0].destination;
    put_raw_app_manifest(&rt, previous);
    rt.host().put_file(path, live.to_vec());
    let approval = review_and_approve_app(&rt, &request).await;
    let result = install_or_upgrade(&rt, request, &approval).await.unwrap();
    assert_eq!(result.summary().failed, 0);
    assert!(rt.host().process_requests().is_empty());
    (app_manifest(&rt).await, rt.host().read(path).await.unwrap())
}

#[tokio::test]
async fn fallback_repair_keeps_generation_when_recording_personal_keys() {
    use crate::install::AppInstallStrategy::JsonMerge;
    use LifecycleOperation::{Install, Upgrade};
    use serde_json::{Value, from_slice, json};
    let rt = update_runtime(true, true, b"fallback");
    let install = app_request(Install, Some("demo"));
    let approval = review_and_approve_app(&rt, &install).await;
    rt.host().queue_successful_output(br#"{"managed":1}"#);
    install_app_approved(&rt, install.clone(), &approval)
        .await
        .unwrap();
    let old = app_manifest(&rt).await;
    assert!(old.entries[0].uses_env);

    let missing = br#"{"b":50}"#;
    let same = br#"{"managed":1,"b":20}"#;
    let keys = &["managed", "b"];
    let review = async |receipt: &AppManifest, live: &[u8], source: &[u8], force| {
        let mut request = install.clone();
        request.force = force;
        let (saved, bytes) = json_fallback(receipt, live, keys, source, request).await;
        (saved, from_slice::<Value>(&bytes).unwrap())
    };
    let (first, filled) = json_fallback(&old, missing, &["managed"], same, install.clone()).await;
    assert_eq!(first, old);
    assert_eq!(
        from_slice::<Value>(&filled).unwrap(),
        json!({"managed":1,"b":50})
    );
    let split = review(&first, &filled, same, false).await;
    assert_eq!(review(&old, missing, same, false).await, split);
    let edited = br#"{"managed":9,"b":50}"#;
    assert_eq!(review(&old, edited, same, true).await, split);

    let changed = review(&old, missing, br#"{"managed":2,"b":20}"#, false).await;
    for ((receipt, mut live), value, expected) in [(split, 1, 1), (changed, 2, 8)] {
        let entry = &receipt.entries[0];
        assert_eq!(entry.uses_env, value == 1);
        assert!(
            matches!(&entry.install_strategy, JsonMerge { personal_keys, .. } if personal_keys.contains("b"))
        );
        assert_eq!(live, json!({"managed":value,"b":50}));
        live["c"] = 60.into();
        let (_, upgraded) = json_fallback(
            &receipt,
            &serde_json::to_vec(&live).unwrap(),
            &["managed", "b", "c"],
            br#"{"managed":8,"b":20,"c":30}"#,
            app_request(Upgrade, Some("demo")),
        )
        .await;
        live["managed"] = expected.into();
        assert_eq!(from_slice::<Value>(&upgraded).unwrap(), live);
    }
}

#[tokio::test]
async fn narrower_generated_json_ownership_keeps_matching_bytes_without_reload() {
    use LifecycleOperation::{Install, Upgrade};
    for (op, generator, add_personal) in [
        (Install, Some(false), false),
        (Install, Some(true), false),
        (Upgrade, Some(true), false),
        (Install, None, false),
        (Upgrade, None, false),
        (Install, None, true),
        (Upgrade, None, true),
    ] {
        let enabled = generator == Some(true);
        let declared: &[&str] = if add_personal {
            &["managed", "personal"]
        } else {
            &["managed"]
        };
        let mut rt = update_runtime_with_keys(
            declared,
            generator.is_some(),
            br#"{"managed":1,"personal":8}"#,
            true,
        );
        if !enabled {
            rt.context_mut_for_test().env.clear();
        }
        let path = rt.context().home_dir.join(".config/demo/config");
        let bytes = br#"{ "old": 4, "managed":1, "personal":2 }"#;
        let mut old = update_entry(true, &path, bytes);
        if !add_personal
            && let crate::install::AppInstallStrategy::JsonMerge { managed_keys, .. } =
                &mut old.install_strategy
        {
            managed_keys.push("old".into());
            old.content_hash =
                crate::runtime::managed_json::managed_json_hash(bytes, managed_keys).unwrap();
        }
        let mut manifest = AppManifest::default();
        manifest.upsert(old);
        put_raw_app_manifest(&rt, &manifest);
        rt.host().put_file(&path, bytes.to_vec());
        let req = app_request(op, Some("demo"));
        let plan = rt.plan_apps(req.clone()).await.unwrap();
        let approval = approval_for(&plan);
        assert_eq!(plans_reload(&plan), enabled);
        if op == Install && !enabled {
            let report = rt
                .preview_install_apps(
                    crate::runtime::AppLifecycleRequest {
                        target: req.target.clone(),
                        dry_run: true,
                        force: false,
                    },
                    &mut crate::runtime::NullObserver,
                    &mut Interaction,
                )
                .await
                .unwrap();
            let row = report
                .lifecycle
                .outcomes
                .iter()
                .find(|r| r.resource.as_deref() == Some("config"))
                .unwrap();
            assert_eq!(
                row.effects,
                [crate::lifecycle::LifecycleEffect::ReceiptWritePreviewed]
            );
            assert_eq!(rt.host().read(&path).await.unwrap(), bytes);
            assert_eq!(app_manifest(&rt).await, manifest);
        }
        if enabled {
            rt.host().queue_successful_output(bytes);
        } else {
            assert_no_target_permissions(&plan, &rt, &path);
            let changed = br#"{"old":4,"managed":1,"personal":9}"#;
            rt.host().put_file(&path, changed.to_vec());
            assert!(
                install_or_upgrade(&rt, req.clone(), &approval)
                    .await
                    .is_err()
            );
            assert_eq!(app_manifest(&rt).await, manifest);
            assert_eq!(rt.host().read(&path).await.unwrap(), changed);
            rt.host().put_file(&path, bytes.to_vec());
        }
        let result = install_or_upgrade(&rt, req.clone(), &approval)
            .await
            .unwrap();
        assert!(
            result
                .outcomes
                .iter()
                .any(|r| r.resource.as_deref() == Some("config")
                    && r.effects == [crate::lifecycle::LifecycleEffect::ReceiptWritten])
        );
        assert_eq!(rt.host().read(&path).await.unwrap(), bytes);
        let mut expected = update_entry(true, &path, bytes);
        expected.uses_env = enabled;
        if add_personal
            && let crate::install::AppInstallStrategy::JsonMerge { personal_keys, .. } =
                &mut expected.install_strategy
        {
            personal_keys.insert("personal".into());
        }
        assert_eq!(app_manifest(&rt).await.entries, [expected]);
        assert_eq!(rt.host().process_requests().len(), usize::from(enabled));
        assert_no_app_journal(&rt).await;
        if generator.is_none() {
            // A different retained value still needs the approved write and reload.
            let previous = br#"{"old":4,"managed":0,"personal":2}"#;
            let old = &mut manifest.entries[0];
            old.content_hash = installed_strategy_hash(&old.install_strategy, previous)
                .unwrap()
                .unwrap();
            put_raw_app_manifest(&rt, &manifest);
            rt.host().put_file(&path, previous.to_vec());
            let plan = rt.plan_apps(req.clone()).await.unwrap();
            assert!(plans_reload(&plan));
            rt.host().queue_successful_output(b"");
            install_or_upgrade(&rt, req, &approval_for(&plan))
                .await
                .unwrap();
            assert_eq!(rt.host().process_requests().len(), 1);
            assert_eq!(
                read_json(rt.host(), &path).await,
                serde_json::json!({"old":4,"managed":1,"personal":2})
            );
        }
    }
}

#[tokio::test]
async fn generated_json_install_recovers_only_the_uncommitted_keys() {
    for existing in [false, true] {
        let rt = update_runtime(true, true, b"fallback");
        let host = rt.host();
        let path = rt.context().home_dir.join(".config/demo/config");
        if existing {
            host.put_file(&path, br#"{"personal":1}"#.to_vec());
        }
        let request = app_request(LifecycleOperation::Install, Some("demo"));
        let approval = review_and_approve_app(&rt, &request).await;
        host.queue_successful_output(br#"{"managed":2}"#);
        host.fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 0);
        let err = install_app_approved(&rt, request, &approval)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("shine app recover"));
        assert_eq!(read_json(host, &path).await["managed"], 2);
        host.put_file(&path, br#"{"managed":2,"personal":3}"#.to_vec());
        recover_pending_app(&rt).await;
        assert_eq!(
            read_json(host, &path).await,
            serde_json::json!({"personal":3})
        );
        assert!(app_manifest(&rt).await.entries.is_empty());
        assert_eq!(host.process_requests().len(), 1);
    }
}

#[tokio::test]
async fn retiring_last_managed_key_at_missing_path_only_publishes_receipt() {
    let gate = "when_env='ENABLE',auto=true,env=[{source='ENABLE',sensitivity='plain'}]";
    let meta = format!(
        "metadata_schema_version=2\ndest='~/.config/demo'\npost_upgrade={{command='reload'}}\n[permissions]\nschema_version=1\ncommands=['reload']\nenvironment=[{{name='ENABLE',sensitivity='plain'}}]\n[[files]]\nsource='config'\ninstall_mode='json-merge'\nmanaged_keys=['managed']\ngenerator={{script='config.sh',{gate}}}\n[[files]]\nsource='sibling'\ngenerator={{script='sibling.sh',{gate}}}\n"
    );
    let snapshot = |manual| {
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                if manual {
                    meta.replacen("auto=true", "auto=false", 1)
                } else {
                    meta.clone()
                }
                .into_bytes(),
            )
            .file("app/demo/config", b"{}".to_vec())
            .file("app/demo/sibling", b"same".to_vec())
            .file("app/demo/config.sh", b"exit 1".to_vec())
            .file("app/demo/sibling.sh", b"exit 0".to_vec())
            .build()
    };
    let ownership = |managed_keys| crate::install::AppInstallStrategy::JsonMerge {
        managed_keys,
        personal_keys: BTreeSet::from(["managed".into()]),
    };
    for (relocating, manual) in [(false, false), (true, false), (false, true)] {
        let mut rt = runtime(snapshot(manual));
        let path = rt.context().home_dir.join(".config/demo/config");
        let mut entry = json_entry("config", &path, "old", br#"{"old":1}"#);
        entry.uses_env = true;
        if manual {
            entry.install_strategy = ownership(vec!["old".into()]);
        }
        if relocating {
            entry.destination = path.with_file_name("previous");
            entry.install_strategy = ownership(vec![]);
            entry.content_hash =
                crate::runtime::managed_json::managed_json_hash(b"{}", &[]).unwrap();
        }
        let mut initial = seed_app_copies(
            &rt,
            &[("app/demo/sibling", &path.with_file_name("sibling"), b"same")],
        )
        .await;
        initial.upsert(entry.clone());
        put_raw_app_manifest(&rt, &initial);
        let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
        if !relocating {
            rt.host()
                .put_file(&path, br#"{"old":1,"managed":18}"#.to_vec());
            let keep = review_and_approve_app(&rt, &request).await;
            assert_eq!(
                upgrade(&rt, request.clone(), &keep).await.unwrap().failed,
                0
            );
            let old = app_manifest(&rt).await;
            let saved = old.find_by_source(&entry.source).unwrap();
            assert_eq!(saved.content_hash, entry.content_hash);
            assert_eq!(saved.install_strategy, ownership(vec!["old".into()]));
            assert!(!saved.install_strategy.has_only_personal_keys());
            // The saved exception outlives deletion of the whole file and re-enabling the generator.
            rt.context_mut_for_test()
                .env
                .insert("ENABLE".into(), "1".into());
            rt.host().remove_file(&path).await.unwrap();
        }
        if manual {
            rt.context_mut_for_test().env.clear();
            let plan = rt.plan_apps(request.clone()).await.unwrap();
            assert!(
                plan.steps
                    .iter()
                    .any(|s| s.kind == Some(PlanStepKindV1::AppPersonalReceiptUpdate))
            );
            rt.context_mut_for_test()
                .env
                .insert("ENABLE".into(), "1".into());
        }
        let old = app_manifest(&rt).await;
        let host = rt.host();
        let plan = rt.plan_apps(request.clone()).await.unwrap();
        assert_no_target_permissions(&plan, &rt, &path);
        // Only the enabled sibling can justify planning a hook. Both attempts yield unchanged bytes.
        assert_eq!(plans_reload(&plan), !relocating);
        let per_attempt = usize::from(!relocating);
        for _ in 0..2 * per_attempt {
            host.queue_successful_output(b"same");
        }
        host.fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 0);
        let err = upgrade(&rt, request.clone(), &approval_for(&plan))
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("failed to write app manifest"),
            "{err:#}"
        );
        assert_eq!(host.process_requests().len(), per_attempt);
        assert_eq!(app_manifest(&rt).await, old);
        assert_no_app_journal(&rt).await;
        assert!(host.metadata(&path).await.unwrap_err().is_not_found());
        let retry = review_and_approve_app(&rt, &request).await;
        let report = upgrade(&rt, request, &retry).await.unwrap();
        assert_eq!(report.failed, 0);
        assert_eq!(report.updated_categories, ["demo"]);
        let manifest = app_manifest(&rt).await;
        let saved = manifest.find_by_source(&entry.source).unwrap();
        assert_eq!(saved.install_strategy, ownership(vec![]));
        assert!(saved.install_strategy.has_only_personal_keys());
        assert_eq!(saved.destination, path);
        for file in [&path, &entry.destination] {
            assert!(host.metadata(file).await.unwrap_err().is_not_found());
        }
        let calls = host.process_requests();
        assert_eq!(calls.len(), 2 * per_attempt);
        assert!(
            calls
                .iter()
                .all(|p| Path::new(&p.program).ends_with("sibling.sh"))
        );
    }
}

#[tokio::test]
async fn strategy_switch_requires_the_reviewed_owner_and_privilege() {
    let rt = update_runtime(true, true, b"fallback");
    let path = rt.context().home_dir.join(".config/demo/config");
    let original = br#"{"managed":1}"#;
    for (source, admin, reason) in [
        ("app/other/config", false, "app_destination_occupied"),
        ("app/demo/config", true, "app_strategy_privilege_changed"),
    ] {
        let mut old = seed_app_copies(&rt, &[(source, &path, original)]).await;
        old.entries[0].requires_admin = admin;
        put_raw_app_manifest(&rt, &old);
        let mut request = app_request(LifecycleOperation::Install, Some("demo"));
        request.force = true;
        let plan = rt.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, reason);
    }
    // A missing trigger defers the merge. The current Copy need not be JSON.
    let mut rt = rt;
    rt.context_mut_for_test().env.clear();
    seed_app_copies(&rt, &[("app/demo/config", &path, b"plain")]).await;
    let plan = rt
        .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
        .await
        .unwrap();
    assert!(plan.is_ready());
    assert_plan_diagnostic(&plan, "app_generator_trigger_missing");
}

#[tokio::test]
async fn app_strategy_switch_recovers_exact_file_and_retries_cleanup() {
    use LifecycleOperation::{Install, Upgrade};
    let check = async |operation, json: bool, present: bool, generator: Option<bool>| {
        let generated = generator == Some(true);
        // A Copy receipt hashes the original bytes, including whitespace.
        let original: &[u8] = if json {
            br#"{ "managed":1, "user": 3 }"#
        } else {
            br#"{ "managed":1 }"#
        };
        let next: &[u8] = if json { br#"{"managed":2}"# } else { b"plain" };
        let mut rt = update_runtime(
            json,
            generator.is_some(),
            if generated { b"fallback" } else { next },
        );
        if !generated {
            rt.context_mut_for_test().env.clear();
        }
        let host = rt.host();
        let path = rt.context().home_dir.join(".config/demo/config");
        let state = &rt.context().shine_dir;
        let journal = state.join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
        if present {
            host.put_file_with_mode(&path, original.to_vec(), 0o100600);
        }
        let mut old = AppManifest::default();
        old.upsert(update_entry(!json, &path, original));
        put_raw_app_manifest(&rt, &old);
        let expected = AppEntry {
            uses_env: generated,
            ..update_entry(json, &path, next)
        };
        let run = async || {
            let request = app_request(operation, Some("demo"));
            let approval = review_and_approve_app(&rt, &request).await;
            if generated {
                host.queue_successful_output(next);
            }
            install_or_upgrade(&rt, request, &approval).await
        };
        host.fail_write_after(state.join("app-manifest.toml"), 0);
        let err = run().await.unwrap_err();
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        let installed = host.read(&path).await.unwrap();
        assert_eq!(app_manifest(&rt).await, old);
        assert_eq!(
            update_entry(json, &path, &installed).content_hash,
            expected.content_hash
        );
        if present {
            assert_eq!(
                host.metadata(&path).await.unwrap().unix_mode,
                Some(0o100600)
            );
            assert!(
                !host
                    .operations()
                    .iter()
                    .any(|o| matches!(o, HostOperation::SetMode { path: p, .. } if p == &path))
            );
        }
        if json && present {
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&installed).unwrap()["user"],
                3
            );
        }

        if !json {
            let err = rt.inspect_apps_read_only(&[]).await.unwrap_err();
            let detail = format!("{err:#}");
            assert!(
                detail.contains("shine app recover")
                    && detail.contains("destination must be a JSON object"),
                "{detail}"
            );
        }

        // Neither the right hash with a different strategy nor later edits permit rollback.
        let mut wrong = old.clone();
        wrong.entries[0].install_strategy = expected.install_strategy.clone();
        put_raw_app_manifest(&rt, &wrong);
        assert!(!rt.plan_app_operation_recovery().await.unwrap().is_ready());
        put_raw_app_manifest(&rt, &old);
        let edit = br#"{"managed":2,"user":4}"#;
        host.put_file_with_mode(
            &path,
            edit.to_vec(),
            if present { 0o100600 } else { 0o100644 },
        );
        assert!(!rt.plan_app_operation_recovery().await.unwrap().is_ready());
        assert_eq!(host.read(&path).await.unwrap(), edit);
        host.put_file(&path, installed.clone());
        if present {
            // A later mode change still blocks rollback, even with matching bytes.
            assert!(!rt.plan_app_operation_recovery().await.unwrap().is_ready());
            host.put_file_with_mode(&path, installed.clone(), 0o100600);
        }

        interrupt_recovery_cleanup(&rt, &journal).await;
        recover_pending_app(&rt).await;
        assert_eq!(host.process_requests().len(), usize::from(generated));
        assert_eq!(app_manifest(&rt).await, old);
        if present {
            assert_eq!(host.read(&path).await.unwrap(), original);
        } else {
            assert!(host.metadata(&path).await.unwrap_err().is_not_found());
        }
        host.fail_remove_after(&journal, 0);
        run().await.unwrap_err();
        let committed = app_manifest(&rt).await;
        assert_eq!(committed.entries, [expected]);
        recover_pending_app(&rt).await;
        assert_eq!(app_manifest(&rt).await, committed);
        assert_eq!(host.read(&path).await.unwrap(), installed);
        assert_eq!(host.process_requests().len(), 2 * usize::from(generated));
    };
    for operation in [Install, Upgrade] {
        for json in [false, true] {
            for present in [false, true] {
                check(operation, json, present, None).await;
                check(operation, json, present, Some(true)).await;
                if operation == Install {
                    check(operation, json, present, Some(false)).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn missing_upgrade_target_recovers_against_its_previous_receipt() {
    use crate::lifecycle::LifecycleEffect::{ReceiptWritten, ResourceWritten};
    use LifecycleOperation::{Install, Upgrade};

    let previous = br#"{"managed":1}"#;
    let next = br#"{"managed":2}"#;
    let check = async |operation, force, json: bool, generated: bool, live: Option<&[u8]>| {
        let rt = update_runtime(json, generated, if generated { b"fallback" } else { next });
        let host = rt.host();
        let path = rt.context().home_dir.join(".config/demo/config");
        let mode = if live.is_some() { 0o100600 } else { 0o100644 };
        let put = |bytes: &[u8]| host.put_file_with_mode(&path, bytes.to_vec(), mode);
        if let Some(bytes) = live {
            put(bytes);
        }
        let backup = (!json && !generated).then(|| crate::install::backup_path(&path));
        if let Some(backup) = &backup {
            host.put_file(backup, b"original".to_vec());
        }
        let entry = |bytes: &[u8]| AppEntry {
            uses_env: generated,
            backup: backup.clone(),
            ..update_entry(json, &path, bytes)
        };
        let mut old = AppManifest::default();
        old.upsert(entry(previous));
        put_raw_app_manifest(&rt, &old);
        let mut request = app_request(operation, Some("demo"));
        request.force = force;
        let apply = async |request: &AppPlanRequest, plan: &PlanV1| -> Result<_> {
            if generated {
                host.queue_successful_output(next);
            }
            let approval = approval_for(plan);
            let lifecycle = if operation == Install {
                install_app_approved(&rt, request.clone(), &approval)
                    .await?
                    .lifecycle
            } else {
                let report = upgrade(&rt, request.clone(), &approval).await?;
                assert_eq!(report.failed, 0);
                assert_eq!(report.updated_categories, ["demo"]);
                report.lifecycle
            };
            assert_eq!(lifecycle.summary().failed, 0);
            Ok(lifecycle
                .outcomes
                .into_iter()
                .find(|row| row.resource.as_deref() == Some("config"))
                .unwrap()
                .effects)
        };
        let run = async |plan: &PlanV1| apply(&request, plan).await;
        let state = &rt.context().shine_dir;
        let journal = state.join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
        let plan = rt.plan_apps(request.clone()).await.unwrap();
        assert_eq!(
            plan.steps
                .iter()
                .any(|s| s.resource.as_deref() == Some("config")
                    && s.kind == Some(PlanStepKindV1::AppFileRecreation)),
            live.is_none()
        );
        host.fail_write_after(state.join("app-manifest.toml"), 0);
        let err = run(&plan).await.unwrap_err();
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        let installed = host.read(&path).await.unwrap();
        assert_eq!(
            update_entry(json, &path, &installed).content_hash,
            entry(next).content_hash
        );
        assert_eq!(app_manifest(&rt).await, old);
        let pending = host.read(&journal).await.unwrap();

        // A missing old receipt cannot turn a repair into an unowned creation.
        put_raw_app_manifest(&rt, &AppManifest::default());
        let conflict = rt.plan_app_operation_recovery().await.unwrap();
        assert!(!conflict.is_ready());
        assert_plan_diagnostic(&conflict, "app_recovery_receipt_conflict");
        assert_eq!(host.read(&path).await.unwrap(), installed);
        assert_eq!(host.read(&journal).await.unwrap(), pending);
        put_raw_app_manifest(&rt, &old);
        let personal = json && (generated || live.is_some());
        if personal {
            put(br#"{"managed":2,"personal":3}"#);
        }
        if let Some(bytes) = live {
            let rollback = crate::action::managed_file_rollback_path(&path);
            assert_eq!(host.read(&rollback).await.unwrap(), bytes);
            interrupt_recovery_cleanup(&rt, &journal).await;
            assert_eq!(host.metadata(&path).await.unwrap().unix_mode, Some(mode));
            if !json {
                assert_eq!(host.read(&path).await.unwrap(), bytes);
            }
        }
        if !json {
            put(b"user edit");
            assert!(!rt.plan_app_operation_recovery().await.unwrap().is_ready());
            assert_eq!(host.read(&path).await.unwrap(), b"user edit");
            put(live.unwrap_or(&installed));
        }
        recover_pending_app(&rt).await;
        assert_eq!(app_manifest(&rt).await, old);
        assert_eq!(host.process_requests().len(), usize::from(generated));
        if let Some(bytes) = live {
            if json {
                assert_eq!(
                    read_json(host, &path).await,
                    serde_json::json!({"managed":9,"personal":3})
                );
            } else {
                assert_eq!(host.read(&path).await.unwrap(), bytes);
            }
            if bytes != previous {
                let normal = rt
                    .plan_apps(app_request(Upgrade, Some("demo")))
                    .await
                    .unwrap();
                assert_plan_diagnostic(&normal, "app_user_modified");
            }
        } else if personal {
            assert_eq!(
                read_json(host, &path).await,
                serde_json::json!({"personal":3})
            );
        } else {
            assert!(host.metadata(&path).await.unwrap_err().is_not_found());
        }
        let retry = rt.plan_apps(request.clone()).await.unwrap();
        if generated && !json {
            host.fail_remove_after(&journal, 0);
            run(&retry).await.unwrap_err();
            assert_eq!(app_manifest(&rt).await.entries, [entry(next)]);
            recover_pending_app(&rt).await;
        } else {
            assert_eq!(
                run(&retry).await.unwrap(),
                [ResourceWritten, ReceiptWritten]
            );
        }
        assert_no_app_journal(&rt).await;
        assert_eq!(host.process_requests().len(), 2 * usize::from(generated));
        assert_eq!(app_manifest(&rt).await.entries, [entry(next)]);
        if personal {
            assert_eq!(
                read_json(host, &path).await,
                serde_json::json!({"managed":2,"personal":3})
            );
        } else {
            assert_eq!(host.read(&path).await.unwrap(), installed);
        }
        if live.is_some() {
            if let Some(backup) = &backup {
                assert_eq!(host.read(backup).await.unwrap(), b"original");
            }
            return;
        }
        // The same receipt already owns a repair with the same content.
        host.remove_file(&path).await.unwrap();
        host.fail_write_after(state.join("app-manifest.toml"), 0);
        let mut conflict = app_manifest(&rt).await;
        conflict
            .entries
            .push(copy_entry("app/other/config", &path, next));
        put_raw_app_manifest(&rt, &conflict);
        let blocked = rt.plan_apps(request.clone()).await.unwrap();
        assert!(!blocked.is_ready());
        assert_plan_diagnostic(&blocked, "app_destination_occupied");
        conflict.entries.pop();
        put_raw_app_manifest(&rt, &conflict);
        let repair = rt.plan_apps(request.clone()).await.unwrap();
        assert_eq!(run(&repair).await.unwrap(), [ResourceWritten]);
        assert_eq!(host.read(&path).await.unwrap(), installed);
        assert_eq!(app_manifest(&rt).await.entries, [entry(next)]);
        assert_no_app_journal(&rt).await;
        let matching = Some(installed.as_slice());
        let modified = Some(br#"{"managed":9,"personal":3}"#.as_slice());
        let mut cases = vec![(None, false), (matching, false), (matching, true)];
        if json {
            cases.push((Some(br#"{"personal":3}"#), false));
            if operation == Install {
                cases.push((modified, false));
            }
        }
        for (before, admin) in cases.into_iter().filter(|_| generated) {
            // A formerly static source can produce the same bytes on its first generation.
            let mut old = app_manifest(&rt).await;
            old.entries[0].uses_env = false;
            old.entries[0].requires_admin = admin;
            put_raw_app_manifest(&rt, &old);
            let calls = host.process_requests().len();
            if json && admin {
                host.put_file(&path, b"{}".to_vec());
                let blocked = rt.plan_apps(request.clone()).await.unwrap();
                assert!(!blocked.is_ready());
                assert_plan_diagnostic(&blocked, "app_recreation_privilege_changed");
            }
            if let Some(bytes) = before {
                host.put_file(&path, bytes.to_vec());
            } else {
                host.remove_file(&path).await.unwrap();
            }
            host.fail_write_after(state.join("app-manifest.toml"), 0);
            let mut request = request.clone();
            if before == modified {
                let preserve = rt.plan_apps(request.clone()).await.unwrap();
                assert_plan_diagnostic(&preserve, "app_user_modified");
                request.force = true;
            }
            let run = async |plan: &PlanV1| apply(&request, plan).await;
            let plan = rt.plan_apps(request.clone()).await.unwrap();
            run(&plan).await.unwrap_err();
            assert_eq!(app_manifest(&rt).await, old);
            assert_no_app_journal(&rt).await;
            if let Some(bytes) = before {
                assert_eq!(host.read(&path).await.unwrap(), bytes);
            } else {
                assert!(host.metadata(&path).await.unwrap_err().is_not_found());
            }
            let retry = rt.plan_apps(request.clone()).await.unwrap();
            let effects = run(&retry).await.unwrap();
            assert_eq!(host.process_requests().len(), calls + 2);
            if before == matching {
                assert_eq!(effects, [ReceiptWritten]);
            } else {
                assert_eq!(effects, [ResourceWritten, ReceiptWritten]);
            }
            let marked = app_manifest(&rt).await;
            let mut expected = entry(next);
            expected.requires_admin = admin;
            assert_eq!(marked.entries, [expected]);
            if let Some(bytes) = before.filter(|_| before != matching) {
                assert_eq!(
                    read_json(host, &path).await,
                    serde_json::json!({"managed":2,"personal":3})
                );
                // A later file failure leaves the marker durable and the user's keys intact.
                put_raw_app_manifest(&rt, &old);
                host.put_file(&path, bytes.to_vec());
                host.fail_write_after(&path, 0);
                let approval = review_and_approve_app(&rt, &request).await;
                host.queue_successful_output(next);
                let result = install_or_upgrade(&rt, request.clone(), &approval)
                    .await
                    .unwrap();
                assert_eq!(result.summary().failed, 1);
                assert_eq!(app_manifest(&rt).await, marked);
                assert_eq!(host.read(&path).await.unwrap(), bytes);
                run(&rt.plan_apps(request.clone()).await.unwrap())
                    .await
                    .unwrap();
                assert_eq!(
                    read_json(host, &path).await,
                    serde_json::json!({"managed":2,"personal":3})
                );
            } else {
                assert_eq!(host.read(&path).await.unwrap(), installed);
            }
            assert_no_app_journal(&rt).await;
            if json {
                let with_personal = br#"{"managed":2,"b":50}"#;
                let (_, upgraded) = json_fallback(
                    &marked,
                    with_personal,
                    &["managed", "b"],
                    br#"{"managed":8,"b":20}"#,
                    app_request(Upgrade, Some("demo")),
                )
                .await;
                assert_eq!(upgraded, with_personal);
            }
        }
        if generated && operation == Install {
            // An untriggered fallback repairs the file without claiming a first generation.
            let mut rt = update_runtime(json, true, next);
            rt.context_mut_for_test().env.clear();
            let mut old = AppManifest::default();
            old.upsert(update_entry(json, &path, next));
            put_raw_app_manifest(&rt, &old);
            rt.host()
                .fail_write_after(state.join("app-manifest.toml"), 0);
            let approval = review_and_approve_app(&rt, &request).await;
            install_app_approved(&rt, request.clone(), &approval)
                .await
                .unwrap();
            assert_eq!(rt.host().read(&path).await.unwrap(), installed);
            assert_eq!(app_manifest(&rt).await, old);
            if json {
                // A fallback that replenishes the same keys keeps their known origin.
                old.entries[0].uses_env = true;
                put_raw_app_manifest(&rt, &old);
                rt.host().put_file(&path, br#"{"personal":3}"#.to_vec());
                let approval = review_and_approve_app(&rt, &request).await;
                let report = install_app_approved(&rt, request.clone(), &approval)
                    .await
                    .unwrap();
                assert!(
                    report
                        .lifecycle
                        .outcomes
                        .iter()
                        .any(|row| row.resource.as_deref() == Some("config")
                            && row.effects == [ResourceWritten]),
                    "{report:?}"
                );
                assert_eq!(app_manifest(&rt).await, old);
                assert_eq!(
                    read_json(rt.host(), &path).await,
                    serde_json::json!({"managed":2,"personal":3})
                );
            }
            assert!(rt.host().process_requests().is_empty());
        }
        if let Some(backup) = &backup {
            assert_eq!(host.read(backup).await.unwrap(), b"original");
        }
    };
    for (json, generated) in [(false, false), (false, true), (true, false), (true, true)] {
        check(Upgrade, false, json, generated, None).await;
        check(Install, false, json, generated, None).await;
        check(Install, true, json, generated, Some(br#"{"managed":9}"#)).await;
    }
    check(Install, true, false, false, None).await;
    check(Install, true, false, false, Some(previous)).await;
}

#[tokio::test]
async fn app_upgrade_update_completion_keeps_receipt_before_commit_and_recovers_failed_save() {
    use crate::runtime::{APP_OPERATION_JOURNAL_FILE, FileSystemObservationHost};
    for (json, old, next) in [
        (false, b"old".as_slice(), b"next".as_slice()),
        (true, br#"{"managed":1,"user":"keep"}"#, br#"{"managed":2}"#),
    ] {
        for fail_receipt in [false, true] {
            let runtime = update_runtime(json, false, next);
            let destination = runtime.context().home_dir.join(".config/demo/config");
            let receipt_path = runtime.context().shine_dir.join("app-manifest.toml");
            let journal = runtime.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE);
            runtime.host().put_file(&destination, old.to_vec());
            let entry = |bytes: &[u8]| update_entry(json, &destination, bytes);
            save_app_receipt(&runtime, entry(old)).await;
            let before_receipt = runtime.host().read(&receipt_path).await.unwrap();
            let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
            let approval = review_and_approve_app(&runtime, &request).await;
            if fail_receipt {
                runtime.host().fail_write_after(&receipt_path, 0);
            }
            let since = runtime.host().operations().len();
            let applied = upgrade(&runtime, request, &approval).await;
            if fail_receipt {
                assert!(applied.is_err());
                assert_eq!(
                    runtime.host().read(&receipt_path).await.unwrap(),
                    before_receipt
                );
                assert!(runtime.host().read(&journal).await.is_ok());
                recover_pending_app(&runtime).await;
                let recovered = runtime.host().read(&destination).await.unwrap();
                if json {
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&recovered).unwrap(),
                        serde_json::from_slice::<serde_json::Value>(old).unwrap()
                    );
                } else {
                    assert_eq!(recovered, old);
                }
                assert_eq!(
                    runtime.host().read(&receipt_path).await.unwrap(),
                    before_receipt
                );
            } else {
                assert_eq!(applied.unwrap().failed, 0);
                let receipt = app_manifest(&runtime).await;
                assert_eq!(
                    receipt.find_by_dest(&destination).unwrap().content_hash,
                    entry(next).content_hash
                );
                let operations = runtime.host().operations();
                let trace = &operations[since..];
                let saved = trace
                    .iter()
                    .position(
                        |op| matches!(op, HostOperation::Write(path) if path == &receipt_path),
                    )
                    .unwrap();
                let rollback = crate::action::managed_file_rollback_path(&destination);
                let cleaned = trace
                    .iter()
                    .position(|op| matches!(op, HostOperation::Remove(path) if path == &rollback))
                    .unwrap();
                assert!(
                    saved < cleaned,
                    "receipt must be durable before rollback cleanup"
                );
                if json {
                    assert_eq!(
                        read_json(runtime.host(), &destination).await["user"],
                        "keep"
                    );
                }
            }
            assert!(runtime.host().read(&journal).await.is_err());
        }
    }
}
