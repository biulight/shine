use super::*;
use crate::lifecycle_plan::{planning_input_versions, review_upgrade_plans};
use shine_core::runtime::{AppPlanRequest, NullObserver, ShellPlanRequest, SysManagedPlanRequest};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
};

struct Interaction;
impl RuntimeInteraction for Interaction {
    fn confirm(&mut self, _: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }
    fn authorize_admin<'a>(
        &'a mut self,
        _: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async { panic!("empty upgrade must not request privilege") })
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
fn config() -> (PathBuf, Config) {
    let root =
        std::env::temp_dir().join(format!("shine-prepared-upgrade-{}", uuid::Uuid::new_v4()));
    let mut config = Config::new_for_test(&root);
    // Model a fresh SHINE_CONFIG_DIR whose state-local presets have not been created.
    config.is_external_presets = true;
    config.allow_missing_presets_root = true;
    (root, config)
}
fn write_malformed_trust_store(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("trust.toml"), "malformed [").unwrap();
}

fn assert_only_state_file(root: &Path, expected: &str) {
    assert!(root.join(expected).is_file(), "missing {expected}");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
}

fn request(config: &Config, domain: &str) -> LifecyclePlanRequest {
    let operation = LifecycleOperation::Upgrade;
    let input_versions = planning_input_versions(config);
    match domain {
        "shell" => LifecyclePlanRequest::Shell(ShellPlanRequest {
            operation,
            target: None,
            force: false,
            purge: false,
            input_versions,
        }),
        "app" => LifecyclePlanRequest::App(AppPlanRequest {
            operation,
            target: None,
            force: false,
            purge: false,
            prune_stale: false,
            adopt_json_keys: Default::default(),
            input_versions,
        }),
        "sys" => LifecyclePlanRequest::Sys(SysManagedPlanRequest {
            operation,
            target: None,
            os_id: "macos".into(),
            input_versions,
        }),
        _ => panic!("unknown fixture domain"),
    }
}
async fn reviews(config: &Config, domains: &[&str]) -> Vec<ReviewedLifecyclePlan> {
    review_upgrade_plans(
        config,
        domains.iter().map(|domain| request(config, domain)),
        true,
        false,
        false,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn upgrade_batch_rejects_missing_extra_duplicate_and_misordered_domains_before_capture() {
    for domains in [
        vec![],
        vec!["shell", "app"],
        vec!["shell", "app", "sys", "sys"],
        vec!["app", "shell", "sys"],
        vec!["shell", "shell", "sys"],
        vec!["shell", "app", "app"],
    ] {
        let (root, config) = config();
        let reviewed = reviews(&config, &domains).await;
        // A capture would fail on this store. Batch shape errors must win without a capture.
        write_malformed_trust_store(&root);
        let error = prepare_upgrade_plans(&config, reviewed)
            .await
            .err()
            .expect("invalid batch");
        assert!(
            error.to_string().starts_with("upgrade requires"),
            "{error:#}"
        );
        assert!(!config.bin_dir().exists());
        assert!(!config.presets_dir().exists());
        assert_only_state_file(&root, "trust.toml");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn upgrade_batch_rejects_non_upgrade_before_preparing_any_domain() {
    let (root, config) = config();
    let mut reviewed = reviews(&config, &["shell", "app", "sys"]).await;
    let LifecyclePlanRequest::Sys(request) = &mut reviewed[2].request else {
        unreachable!()
    };
    request.operation = LifecycleOperation::Install;
    write_malformed_trust_store(&root);
    let error = prepare_upgrade_plans(&config, reviewed)
        .await
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("managed Sys upgrade Plan third"),
        "{error:#}"
    );
    assert_only_state_file(&root, "trust.toml");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn later_domain_prevalidation_failure_never_executes_earlier_domains() {
    let (root, config) = config();
    let reviewed = reviews(&config, &["shell", "app", "sys"]).await;
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("sys-manifest.toml"), "schema_version = 999\n").unwrap();
    assert!(prepare_upgrade_plans(&config, reviewed).await.is_err());
    assert_only_state_file(&root, "sys-manifest.toml");
    assert!(!config.bin_dir().exists());
    assert!(!config.presets_dir().exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn prepared_upgrade_rechecks_env_after_waiting_for_the_domain_lock() {
    use shine_core::runtime::FileSystemHost;
    for domain in ["shell", "sys"] {
        let (root, mut config) = config();
        let env = root.join("shine.env.toml");
        config
            .config_inputs
            .push(crate::config::ConfigInput::capture(&env).await.unwrap());
        let reviewed = reviews(&config, &[domain]).await.remove(0);
        let runtime = prepare_runtime(&config, &reviewed).await.unwrap();
        let blocker = RealHost
            .acquire_operation_lock(&root.join(format!("{domain}-lifecycle.lock")))
            .await
            .unwrap();
        let mut observer = NullObserver;
        let mut interaction = Interaction;
        let execution = execute_reviewed(
            &config,
            runtime,
            reviewed,
            Default::default(),
            &mut observer,
            &mut interaction,
        );
        tokio::pin!(execution);
        tokio::select! {
            _ = &mut execution => panic!("{domain} finished before acquiring its lock"),
            _ = wait_for_app_lock(&root) => {}
        }
        std::fs::write(&env, "KEY='new'").unwrap();
        drop(blocker);
        let error = execution
            .await
            .err()
            .expect("stale upgrade after lock wait");
        assert!(
            format!("{error:#}").contains("configuration changed"),
            "{error:#}"
        );
        assert!(!root.join(format!("{domain}-manifest.toml")).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn prepared_domains_return_their_reports_and_still_revalidate_at_apply() {
    let (root, config) = config();
    let reviewed = reviews(&config, &["shell", "app", "sys"]).await;
    let prepared = prepare_upgrade_plans(&config, reviewed).await.unwrap();
    assert!(!root.exists(), "prevalidation must not initialize state");
    let options = ExecutionOptions::default();
    let shell = prepared
        .shell
        .execute(&config, options, &mut NullObserver, &mut Interaction)
        .await
        .unwrap();
    assert!(shell.runs.is_empty());
    let app = prepared
        .app
        .execute(&config, options, &mut NullObserver, &mut Interaction)
        .await
        .unwrap();
    assert!(app.files.is_empty());
    let sys = prepared
        .sys
        .into_managed()
        .execute(&config, options, &mut NullObserver, &mut Interaction)
        .await
        .unwrap();
    assert!(sys.items.is_empty());
    std::fs::remove_dir_all(&root).unwrap();

    let reviewed = reviews(&config, &["shell", "app", "sys"]).await;
    let prepared = prepare_upgrade_plans(&config, reviewed).await.unwrap();
    std::fs::create_dir_all(&root).unwrap();
    // Preparation does not replace Core's live approval checks.
    std::fs::write(
        root.join("app-manifest.toml"),
        "schema_version = 1\nentries = []\n",
    )
    .unwrap();
    let error = prepared
        .app
        .execute(&config, options, &mut NullObserver, &mut Interaction)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("the Plan changed after approval"),
        "{error:#}"
    );
    assert!(!config.bin_dir().exists());
    assert!(!config.presets_dir().exists());
    assert!(!root.join("app-operation-journal.toml").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn singleton_handoffs_reject_other_domains_before_capture() {
    let (root, config) = config();
    let [shell, app, other_app]: [ReviewedLifecyclePlan; 3] =
        reviews(&config, &["shell", "app", "app"])
            .await
            .try_into()
            .unwrap();
    write_malformed_trust_store(&root);
    for error in [
        PreparedAppUpgrade::prepare(&config, shell)
            .await
            .err()
            .unwrap(),
        PreparedShellUpgrade::prepare(&config, app)
            .await
            .err()
            .unwrap(),
        PreparedSysManaged::prepare(&config, other_app)
            .await
            .err()
            .unwrap(),
    ] {
        assert!(
            error.to_string().starts_with("unexpected reviewed request"),
            "{error:#}"
        );
    }
    assert_only_state_file(&root, "trust.toml");
    std::fs::remove_dir_all(root).unwrap();
}

async fn wait_for_app_lock(root: &Path) {
    let path = root.join("app-lifecycle.lock");
    loop {
        if path.exists() {
            let probe = std::fs::File::options()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap();
            match probe.try_lock() {
                Err(std::fs::TryLockError::WouldBlock) => break,
                Err(error) => panic!("checking App lock: {error}"),
                Ok(()) => probe.unlock().unwrap(),
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

async fn prepare_install(
    config: &Config,
    domain: &str,
    one_time_consent: bool,
) -> (ReviewedLifecyclePlan, CoreRuntime<RealHost>) {
    let mut req = request(config, domain);
    match &mut req {
        LifecyclePlanRequest::App(r) => {
            r.operation = LifecycleOperation::Install;
            r.target = Some("demo".into());
        }
        LifecyclePlanRequest::Shell(r) => {
            r.operation = LifecycleOperation::Install;
            r.target = Some("demo/tool".into());
        }
        _ => unreachable!(),
    }
    let reviewed = if one_time_consent {
        let runtime_identity = crate::lifecycle_plan::configuration::RuntimeIdentity::default();
        let revision = crate::lifecycle_plan::verified_config(config, runtime_identity.clone())
            .await
            .unwrap()
            .revision;
        let review = crate::core_runtime::frontend_from_config(config)
            .await
            .unwrap()
            .with_configuration_revision(Some(revision))
            .into_trusted()
            .review_with_code_confirmation(req.service_request())
            .await
            .unwrap();
        assert!(review.ensure_automation_allowed().is_err());
        ReviewedLifecyclePlan {
            runtime_identity,
            converged_upgrade: false,
            pending: vec![],
            has_upgrade_action: false,
            request: req,
            approved: review.approve_after_human_confirmation().unwrap(),
        }
    } else {
        crate::lifecycle_plan::review_plans(config, [req], true)
            .await
            .unwrap()
            .remove(0)
    };
    let runtime = prepare_runtime(config, &reviewed).await.unwrap();
    (reviewed, runtime)
}

#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn waiting_shell_rechecks_preset_helper_and_persistent_trust() {
    use shine_core::runtime::FileSystemHost;
    let (root, mut config) = config();
    config.allow_missing_presets_root = false;
    let guard = crate::test_support::env_lock();
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::env::set_current_dir(&project).unwrap();
    let category = root.join("presets/shell/demo");
    std::fs::create_dir_all(&category).unwrap();
    std::fs::write(category.join("shine.toml"), "[[files]]\nsource = 'tool.ts'\ntarget = 'tool'\nruntime = 'bun'\nplatforms = ['unix','windows']\n[files.permissions]\nschema_version = 1\n").unwrap();
    std::fs::write(category.join("tool.ts"), "import './_helper.ts';").unwrap();
    let helper = category.join("_helper.ts");
    std::fs::write(&helper, "export const n = 1").unwrap();
    for change in ["helper", "revoke", "project"] {
        match change {
            #[cfg(unix)]
            "helper" => crate::trust::grant_development_for_test(&config, "shell/demo/tool").await,
            "project" => assert!(!root.join("trust.toml").exists()),
            _ => crate::trust::grant_current_for_test(&config, "shell/demo/tool").await,
        }
        let (reviewed, runtime) = prepare_install(&config, "shell", change == "project").await;
        let blocker = RealHost
            .acquire_operation_lock(&root.join("shell-lifecycle.lock"))
            .await
            .unwrap();
        let mut observer = NullObserver;
        let mut interaction = Interaction;
        let execution = execute_reviewed(
            &config,
            runtime,
            reviewed,
            Default::default(),
            &mut observer,
            &mut interaction,
        );
        tokio::pin!(execution);
        tokio::select! {
            _ = &mut execution => panic!("finished before Shell lock"),
            _ = wait_for_app_lock(&root) => {}
        }
        let expected = match change {
            "helper" => {
                std::fs::write(&helper, "export const n = 2").unwrap();
                "preset source changed"
            }
            "revoke" => {
                std::fs::remove_file(root.join("trust.toml")).unwrap();
                "persistent trust changed"
            }
            _ => {
                std::fs::write(project.join("shine.config.toml"), "[broken").unwrap();
                ""
            }
        };
        drop(blocker);
        let result = execution.await;
        let receipt = root.join("shell-manifest.toml");
        if change == "project" {
            result.unwrap();
            assert!(receipt.is_file());
            assert!(!root.join("trust.toml").exists());
            assert!(config.bin_dir().read_dir().unwrap().next().is_some());
        } else {
            let error = result.err().expect("stale inputs");
            assert!(format!("{error:#}").contains(expected), "{error:#}");
            assert!(!receipt.exists());
            assert!(!config.bin_dir().exists());
            assert!(!root.join("installed").exists());
        }
        assert!(
            !root
                .join(shine_core::runtime::SHELL_OPERATION_JOURNAL_FILE)
                .exists()
        );
    }
    drop(guard);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn waiting_app_rechecks_env_after_admin_lock() {
    use shine_core::runtime::PrivilegedFileSystemHost;
    let (root, mut config) = config();
    let category = root.join("presets/app/demo");
    std::fs::create_dir_all(&category).unwrap();
    let env = root.join("shine.env.toml");
    std::fs::write(
        category.join("shine.toml"),
        "dest = '~/.config/demo'\n[[files]]\nsource = 'demo.conf'\n",
    )
    .unwrap();
    std::fs::write(category.join("demo.conf"), "approved").unwrap();
    let dest = root.join(".config/demo/demo.conf");
    for change in ["missing", "edit", "source"] {
        config.config_inputs = vec![crate::config::ConfigInput::capture(&env).await.unwrap()];
        let (reviewed, runtime) = prepare_install(&config, "app", false).await;
        let blocker = RealHost.acquire_privileged_operation().await.unwrap();
        let mut observer = NullObserver;
        let mut interaction = Interaction;
        let execution = execute_reviewed(
            &config,
            runtime,
            reviewed,
            Default::default(),
            &mut observer,
            &mut interaction,
        );
        tokio::pin!(execution);
        tokio::select! {
            _ = &mut execution => panic!("finished before admin lock"),
            _ = wait_for_app_lock(&root) => {}
        }
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(250), &mut execution)
                .await
                .is_err()
        );
        let expected = if change == "source" {
            std::fs::write(category.join("demo.conf"), "new approved bytes").unwrap();
            "preset source changed"
        } else {
            std::fs::write(&env, format!("KEY='PRIVATE_INPUT_CANARY_{change}'")).unwrap();
            "configuration changed"
        };
        drop(blocker);
        let result = execution.await;
        assert!(!dest.exists(), "installed after {change}");
        let error = result.err().expect("stale inputs");
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert!(!format!("{error:#}").contains("PRIVATE_INPUT_CANARY"));
        assert!(!root.join("app-manifest.toml").exists());
        assert!(
            !root
                .join(shine_core::runtime::APP_OPERATION_JOURNAL_FILE)
                .exists()
        );
    }
    config.config_inputs = vec![crate::config::ConfigInput::capture(&env).await.unwrap()];
    let (reviewed, runtime) = prepare_install(&config, "app", false).await;
    execute_reviewed(
        &config,
        runtime,
        reviewed,
        Default::default(),
        &mut NullObserver,
        &mut Interaction,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new approved bytes");
    assert!(root.join("app-manifest.toml").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn stage46_review_and_preparation_bind_the_runtime_directory() {
    let (root, config) = config();
    std::fs::create_dir(&root).unwrap();
    let old = root.with_extension("old");
    for prepared in [false, true] {
        let reviewed = reviews(&config, &["shell", "app", "sys"]).await;
        let replace = || {
            std::fs::rename(&root, &old).unwrap();
            std::fs::create_dir(&root).unwrap();
        };
        let error = if prepared {
            let plans = prepare_upgrade_plans(&config, reviewed).await.unwrap();
            replace();
            plans
                .shell
                .execute(
                    &config,
                    Default::default(),
                    &mut NullObserver,
                    &mut Interaction,
                )
                .await
                .err()
        } else {
            replace();
            prepare_upgrade_plans(&config, reviewed).await.err()
        }
        .expect("approval cannot transfer to another directory");
        assert!(format!("{error:#}").contains("configuration"), "{error:#}");
        assert!(!root.join("app-lifecycle.lock").exists());
        std::fs::remove_dir(&root).unwrap();
        std::fs::rename(&old, &root).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn prepared_batch_rejects_redirected_identical_source_before_first_domain() {
    let (root, config) = config();
    let alias = config.presets_dir();
    for dir in ["first", "second"] {
        let base = root.join(dir);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("same"), "bytes").unwrap();
    }
    std::os::unix::fs::symlink(root.join("first"), alias).unwrap();
    let reviewed = reviews(&config, &["shell", "app", "sys"]).await;
    let prepared = prepare_upgrade_plans(&config, reviewed).await.unwrap();
    std::fs::remove_file(alias).unwrap();
    std::os::unix::fs::symlink(root.join("second"), alias).unwrap();
    let error = prepared
        .shell
        .execute(
            &config,
            Default::default(),
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .err()
        .expect("redirected presets");
    assert!(
        format!("{error:#}").contains("preset source changed"),
        "{error:#}"
    );
    assert!(!root.join("app-lifecycle.lock").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn failed_full_source_check_cannot_be_revived_by_a_later_file() {
    use crate::lifecycle_plan::configuration::{apply_inputs, verified_config};
    let (root, config) = config();
    let category = config.presets_dir().join("app/demo");
    std::fs::create_dir_all(&category).unwrap();
    let path = category.join("helper");
    std::fs::write(&path, "one").unwrap();
    let runtime = crate::core_runtime::from_config(&config).await.unwrap();
    let check = apply_inputs(
        &config,
        &runtime,
        &request(&config, "app"),
        verified_config(&config, Default::default())
            .await
            .unwrap()
            .inputs,
        None,
    )
    .await
    .unwrap();
    check.verify_uncontended().await.unwrap();
    std::fs::write(&path, "two").unwrap();
    assert!(check.verify().await.is_err());
    std::fs::write(&path, "one").unwrap();
    assert!(check.verify_uncontended().await.is_err());
    assert!(check.verify().await.is_err());
    std::fs::remove_dir_all(root).unwrap();
}

async fn prepare_sys_first(config: &Config, items: &[&str]) -> PreparedSysManaged {
    let sys = config.presets_dir().join("sys/macos");
    std::fs::create_dir_all(&sys).unwrap();
    let mut text = "version=2\n".to_owned();
    for &id in items {
        text.push_str(&format!("[[items]]\nid='{id}'\nlabel='{id}'\nmode='managed'\ndriver='managed-file'\npermissions={{schema_version=1}}\n[items.config]\nsource='data'\ntarget='~/{id}'\n"));
    }
    std::fs::write(sys.join("shine.toml"), text).unwrap();
    std::fs::write(sys.join("data"), "one").unwrap();
    for &id in items {
        let mut req = request(config, "sys");
        if let LifecyclePlanRequest::Sys(r) = &mut req {
            r.operation = LifecycleOperation::Install;
            r.target = Some(id.into());
        }
        let install = crate::lifecycle_plan::review_plans(config, [req], true)
            .await
            .unwrap()
            .remove(0);
        PreparedSysManaged::prepare(config, install)
            .await
            .unwrap()
            .execute(
                config,
                Default::default(),
                &mut NullObserver,
                &mut Interaction,
            )
            .await
            .unwrap();
    }
    std::fs::write(sys.join("data"), "two").unwrap();
    let plans = reviews(config, &["shell", "app", "sys"]).await;
    assert!(
        plans[0].converged_upgrade && plans[1].converged_upgrade && !plans[2].converged_upgrade
    );
    let prepared = prepare_upgrade_plans(config, plans).await.unwrap();
    prepared
        .shell
        .execute(
            config,
            Default::default(),
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    prepared
        .app
        .execute(
            config,
            Default::default(),
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    prepared.sys.into_managed()
}

#[tokio::test]
async fn sys_first_write_still_rechecks_a_converged_app_after_waiting() {
    use shine_core::runtime::FileSystemHost;
    let (root, config) = config();
    let prepared = prepare_sys_first(&config, &["first"]).await;
    let target = root.join("first");
    assert_eq!(std::fs::read(&target).unwrap(), b"one");
    let lock = RealHost
        .acquire_operation_lock(&root.join("sys-lifecycle.lock"))
        .await
        .unwrap();
    let mut observer = NullObserver;
    let mut interaction = Interaction;
    let execution = prepared.execute(&config, Default::default(), &mut observer, &mut interaction);
    tokio::pin!(execution);
    tokio::select! {
        _ = &mut execution => panic!("Sys finished before acquiring its lock"),
        _ = wait_for_app_lock(&root) => {}
    }
    std::fs::write(
        root.join("app-manifest.toml"),
        "schema_version = 1\nentries = []\n",
    )
    .unwrap();
    drop(lock);
    let result = execution.await;
    assert_eq!(std::fs::read(&target).unwrap(), b"one", "{result:?}");
    assert!(result.is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn stage42_wait_after_two_sys_commits_checks_only_the_remaining_action() {
    use shine_core::runtime::{PrivilegedFileSystemHost, RuntimeEvent};
    use std::time::Duration;
    // A private temp root isolates the native operation lock from other tests.
    if std::env::var_os("SHINE_TEST_SYS_WAIT").is_none() {
        let (tmp, _) = config();
        std::fs::create_dir_all(&tmp).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("stage42_wait_after_two_sys_commits_checks_only_the_remaining_action")
            .env("SHINE_TEST_SYS_WAIT", "1")
            .env("TMP", &tmp)
            .env("TEMP", &tmp)
            .env("TMPDIR", &tmp)
            .output()
            .unwrap();
        std::fs::remove_dir_all(tmp).unwrap();
        assert!(result.status.success(), "{result:?}");
        return;
    }
    struct Pause(Option<tokio::sync::oneshot::Sender<std::fs::File>>);
    impl RuntimeObserver for Pause {
        fn emit(&mut self, event: RuntimeEvent) {
            if matches!(event, RuntimeEvent::Progress {code:"sys_managed_item",target} if target=="third")
            {
                let lock = std::fs::File::options()
                    .read(true)
                    .write(true)
                    .open(RealHost.privileged_lock_path().unwrap())
                    .unwrap();
                lock.try_lock().unwrap();
                self.0.take().unwrap().send(lock).unwrap();
            }
        }
    }
    for edit in [false, true] {
        let (root, config) = config();
        let prepared = prepare_sys_first(&config, &["first", "second", "third"]).await;
        let (send, recv) = tokio::sync::oneshot::channel();
        let mut observer = Pause(Some(send));
        let mut interaction = Interaction;
        let execution =
            prepared.execute(&config, Default::default(), &mut observer, &mut interaction);
        tokio::pin!(execution);
        let lock = tokio::select! {
            early=&mut execution=>panic!("no third item: {early:?}"),
            lock=recv=>lock.unwrap(),
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(250), &mut execution)
                .await
                .is_err()
        );
        let third = root.join("third");
        let receipt = root.join("sys-manifest.toml");
        let committed = std::fs::read(&receipt).unwrap();
        assert_eq!(std::fs::read(&third).unwrap(), b"one");
        if edit {
            std::fs::write(&third, "mine").unwrap();
        }
        drop(lock);
        let result = execution.await;
        for id in ["first", "second"] {
            assert_eq!(std::fs::read(root.join(id)).unwrap(), b"two");
        }
        if edit {
            let error = result.unwrap_err();
            assert_eq!(std::fs::read(&third).unwrap(), b"mine");
            assert_eq!(std::fs::read(&receipt).unwrap(), committed);
            assert!(
                format!("{error:#}").contains("2 Sys changes were kept"),
                "{error:#}"
            );
        } else {
            assert_eq!(result.unwrap().summary.updated, 3);
            assert_eq!(std::fs::read(&third).unwrap(), b"two");
        }
        assert!(!root.join("sys-operation-journal.toml").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
