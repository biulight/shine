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
        // Both domains lock App first. Observe the actual OS lock before changing the input.
        let wait = async {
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
        };
        tokio::select! {
            _ = &mut execution => panic!("{domain} finished before acquiring its lock"),
            _ = wait => {}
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
