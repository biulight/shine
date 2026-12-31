//! Isolated writer and restart probes. Only the unit-test binary has checkpoints.
use super::*;
use crate::config::{ConfigInput, ProxyMapping, ProxySource};
use std::{
    fs,
    process::Command as Process,
    time::{Duration, Instant},
};

fn snapshot(root: &Path) -> Config {
    let mut config = Config::new_for_test(root);
    let input = ConfigInput::capture_sync(config.config_path()).unwrap();
    #[derive(Deserialize)]
    struct Rules {
        #[serde(default)]
        env_proxy: Vec<EnvProxyRule>,
    }
    config.env_proxy = toml::from_str::<Rules>(input.contents.as_deref().unwrap_or_default())
        .unwrap()
        .env_proxy;
    config.config_inputs = vec![input];
    config
}

pub(super) async fn grant(
    root: &Path,
    target: &str,
    hook: impl FnMut(&Path, bool) -> Result<()>,
) -> Result<()> {
    grant_for(root, "demo", &root.join(target), true, hook).await
}

pub(super) async fn grant_for(
    root: &Path,
    command: &str,
    target: &Path,
    windows: bool,
    hook: impl FnMut(&Path, bool) -> Result<()>,
) -> Result<()> {
    // Leave rule parsing to the transaction, including malformed preimages.
    let mut config = Config::new_for_test(root);
    config
        .config_inputs
        .push(ConfigInput::capture_sync(config.config_path())?);
    let rule = EnvProxyRule {
        command: command.into(),
        mapping: ProxyMapping::Bound {
            grant_id: uuid::Uuid::new_v4().to_string(),
            mappings: vec!["TOKEN=CHILD".into()],
            source: ProxySource::Project,
        },
        enabled: true,
    };
    transaction::run(
        &config,
        command,
        windows,
        Operation::Grant {
            rule: &rule,
            target,
        },
        None,
        |_| {
            for name in ["proxy-lifecycle.lock", "config-write.lock"] {
                fs::File::options()
                    .read(true)
                    .write(true)
                    .open(root.join(name))?
                    .try_lock()
                    .expect("lock held during review");
            }
            Ok(())
        },
        hook,
    )
    .await
}

pub(super) fn write_program(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

// A single historical installation, with no edit, repair or publication logic.
pub(super) async fn legacy_fixture(config: &Config, target: &Path, windows: bool) {
    let root = config.shine_dir();
    fs::create_dir_all(config.bin_dir()).unwrap();
    let paths = launcher::paths("demo", root, windows).unwrap();
    for (path, bytes) in paths
        .iter()
        .zip(prepare_shims("demo", target, root, windows).unwrap())
    {
        write_program(path.declared(), &bytes);
    }
    let manifest = ProxyManifest {
        entries: BTreeMap::from([("demo".into(), Receipt::Legacy(target.into()))]),
    };
    fs::write(manifest_path(root), toml::to_string(&manifest).unwrap()).unwrap();
    crate::persist::atomic_write_private_new(
        config.config_path(),
        b"schema_version=2\n[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\n",
    )
    .await
    .unwrap();
}

async fn setup(root: &Path, kind: &str) {
    for name in ["a.exe", "b.exe"] {
        write_program(&root.join(name), b"fixture, never executed");
    }
    match kind {
        "legacy" => legacy_fixture(&Config::new_for_test(root), &root.join("a.exe"), true).await,
        "bound" => grant(root, "a.exe", |_, _| Ok(())).await.unwrap(),
        "first" => (),
        _ => unreachable!(),
    }
}

async fn images(root: &Path) -> Vec<Option<FileSnapshot>> {
    let mut paths = launcher::paths("demo", root, true).unwrap();
    for file in ["config.toml", "proxy-manifest.toml"] {
        paths.push(OutputPath::new(root, &root.join(file)).unwrap());
    }
    capture_files(&paths).await.unwrap()
}

const CASES: [(&str, usize); 3] = [("first", 5), ("legacy", 6), ("bound", 2)];

#[tokio::test]
async fn f17_proxy_reported_failures_restore_both_receipt_images() {
    let order = [
        "config.toml",
        "proxy-manifest.toml",
        "bin/demo",
        "bin/demo.cmd",
        "bin/demo.ps1",
        "proxy-manifest.toml",
    ];
    for (kind, writes) in CASES {
        let root = crate::test_support::make_temp_dir("shine-f17-write").await;
        setup(&root, kind).await;
        let before = images(&root).await;
        for fault in 0..writes * 2 {
            let mut index = 0;
            let error = grant(&root, "b.exe", |path, visible| {
                assert_eq!(path, root.join(order[index / 2]), "{kind} {fault}");
                assert_eq!(visible, index % 2 == 1);
                if index == fault {
                    bail!("reported failure");
                }
                index += 1;
                Ok(())
            })
            .await
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("reported failure"),
                "{error:#}"
            );
            assert_eq!(error.is::<crate::persist::WritePublished>(), fault % 2 == 1);
            assert!(images(&root).await == before, "{kind} {fault}");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

pub(super) async fn probe(root: &Path, legacy: bool) -> Result<PathBuf> {
    let config = snapshot(root);
    let target = root.join("a.exe");
    verified_launch(
        &config,
        legacy.then_some(target.as_path()),
        "demo",
        true,
        async { Ok(snapshot(root)) },
        async |c| {
            // A project disable permits pass-through only for a complete installation.
            c.project_proxy = Some(toml::from_str("disable=['demo']").unwrap());
            Ok(())
        },
        |cmd| Ok(PathBuf::from(cmd.as_std().get_program())),
    )
    .await
}

#[tokio::test]
async fn f17_proxy_migration_only_claims_recorded_legacy_members() {
    let root = crate::test_support::make_temp_dir("shine-f17-members").await;
    setup(&root, "legacy").await;
    let absent = root.join("bin/demo.ps1");
    let old = fs::read(&absent).unwrap();
    fs::remove_file(&absent).unwrap();
    let mut partial = None;
    grant(&root, "b.exe", |path, after| {
        if after && path == root.join("bin/demo") {
            partial = Some(fs::read(manifest_path(&root))?);
        }
        Ok(())
    })
    .await
    .unwrap();
    fs::write(manifest_path(&root), partial.unwrap()).unwrap();
    for unexpected in [old, b"local edit".to_vec()] {
        fs::write(&absent, unexpected).unwrap();
        let before = images(&root).await;
        assert!(probe(&root, false).await.is_err());
        assert!(grant(&root, "b.exe", |_, _| panic!("write")).await.is_err());
        for review in [None, Some((true, false)), Some((false, true))] {
            assert!(
                uninstall_reviewed(&snapshot(&root), "demo", true, review)
                    .await
                    .is_err()
            );
        }
        assert!(images(&root).await == before);
    }
    fs::remove_file(&absent).unwrap();
    grant(&root, "b.exe", |_, _| Ok(())).await.unwrap();
    assert_eq!(probe(&root, false).await.unwrap(), root.join("b.exe"));
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f16_proxy_grant_rechecks_the_journal_before_publishing_user_rules() {
    let root = crate::test_support::make_temp_dir("shine-f16-grant").await;
    setup(&root, "bound").await;
    let before = images(&root).await;
    let journal = root.join(".shine-overlay-clone-switch.json");
    let error = grant(&root, "b.exe", |path, after| {
        if !after && path == root.join("config.toml") {
            fs::write(&journal, "pending")?;
        }
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(format!("{error:#}").contains("shine preset pull"));
    assert!(images(&root).await == before);
    assert_eq!(fs::read(journal).unwrap(), b"pending");
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f17_proxy_does_not_commit_over_concurrent_launcher_edits() {
    let root = crate::test_support::make_temp_dir("shine-f17-edit").await;
    setup(&root, "legacy").await;
    let edited = root.join("bin/demo.cmd");
    let err = grant(&root, "b.exe", |path, after| {
        if after && path == root.join("bin/demo.ps1") {
            fs::write(&edited, "local edit")?;
        }
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.to_string().contains("rollback incomplete"), "{err:#}");
    assert_eq!(fs::read(&edited).unwrap(), b"local edit");
    assert!(probe(&root, true).await.is_err());
    assert!(probe(&root, false).await.is_err());
    fs::remove_file(edited).unwrap();
    grant(&root, "b.exe", |_, _| Ok(())).await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

// Run in the fresh reader process with project injection enabled. Count
// backend calls independently of the launch callback, even on refusal.
async fn probe_enabled(root: &Path, legacy: bool, expected: Option<&str>) {
    let config = snapshot(root);
    let target = root.join("a.exe");
    let mut starts = 0;
    let result = verified_launch(
        &config,
        legacy.then_some(target.as_path()),
        "demo",
        true,
        async { Ok(snapshot(root)) },
        async |c| c.apply_project(None).await,
        |cmd| {
            starts += 1;
            assert!(
                cmd.as_std()
                    .get_envs()
                    .any(|(k, v)| k == "CHILD" && v == Some("PRIVATE_CANARY_USER".as_ref()))
            );
            Ok(PathBuf::from(cmd.as_std().get_program()))
        },
    )
    .await;
    assert_eq!(starts, usize::from(expected.is_some()), "{result:?}");
    let calls = root.join("calls");
    assert_eq!(fs::read_to_string(&calls).unwrap(), "gpg\n".repeat(starts));
    fs::write(calls, "").unwrap();
    match expected {
        Some(name) => assert_eq!(result.unwrap(), root.join(name)),
        None => assert!(result.is_err()),
    }
}

async fn restart(root: &Path, kind: &str, point: usize, writes: usize) {
    let before = images(root).await;
    let old = point == 0 && kind != "first";
    let complete = old || point == writes;
    let legacy = old && kind == "legacy";
    let expected = (complete && !legacy).then_some(if old { "a.exe" } else { "b.exe" });
    probe_enabled(root, legacy, expected).await;
    let result = probe(root, legacy).await;
    if complete {
        assert_eq!(
            result.unwrap(),
            root.join(if old { "a.exe" } else { "b.exe" })
        );
    } else {
        assert!(result.is_err());
    }
    if !legacy {
        assert!(probe(root, true).await.is_err());
    }
    assert!(fs::read(root.join("calls")).unwrap().is_empty());
    let config = snapshot(root);
    let manifest = load_manifest(root).await.unwrap();
    let status = View::read(&config, true)
        .unwrap()
        .installation_status(&manifest, "demo")
        .await;
    if complete {
        assert_eq!(status.unwrap(), Effective::Enabled);
    } else if point == 0 {
        assert_eq!(status.unwrap(), Effective::Absent);
    } else {
        assert!(status.is_err());
    }
    if kind == "legacy" && (2..writes).contains(&point) {
        assert!(matches!(
            manifest.entries.get("demo"),
            Some(Receipt::Bound {
                migration: Some(_),
                ..
            })
        ));
    }
    assert!(images(root).await == before);
    if point % 2 == 1 && !manifest.entries.is_empty() {
        uninstall_reviewed(&config, "demo", true, Some((false, true)))
            .await
            .unwrap();
        assert!(images(root).await[..3].iter().all(Option::is_none));
    }
    grant(root, "b.exe", |_, _| Ok(())).await.unwrap();
    probe_enabled(root, false, Some("b.exe")).await;
    assert_eq!(probe(root, false).await.unwrap(), root.join("b.exe"));
    assert!(fs::read(root.join("calls")).unwrap().is_empty());
    uninstall_reviewed(&snapshot(root), "demo", true, None)
        .await
        .unwrap();
    assert!(images(root).await[..3].iter().all(Option::is_none));
    assert!(snapshot(root).env_proxy.is_empty());
    assert!(load_manifest(root).await.unwrap().entries.is_empty());
}

#[tokio::test]
async fn f17_proxy_killed_writer_and_fresh_reader() {
    const TEST: &str = "env::proxy::publication::f17_proxy_killed_writer_and_fresh_reader";
    if let Ok(mode) = std::env::var("SHINE_F17_CHILD") {
        let root = PathBuf::from(std::env::var_os("SHINE_CONFIG_DIR").unwrap());
        assert_eq!(
            root.canonicalize().unwrap(),
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("shine-f17-kill-")
        );
        let (case, point) = mode.split_once(':').unwrap();
        let (kind, writes) = CASES[case.parse::<usize>().unwrap()];
        let point = point.parse().unwrap();
        if root.join("waiting").exists() {
            restart(&root, kind, point, writes).await;
        } else {
            let mut index = 0;
            grant(&root, "b.exe", |_, after| {
                index += usize::from(after);
                if (after || point == 0) && index == point {
                    fs::write(root.join("waiting"), "")?;
                    loop {
                        std::thread::park();
                    }
                }
                Ok(())
            })
            .await
            .unwrap();
            panic!("checkpoint missed");
        }
        return;
    }
    // Compile once outside the writer roots. Both complete and interrupted
    // installations must take the encrypted path on every platform.
    let tools = crate::test_support::make_temp_dir("shine-f17-tools").await;
    let backend = tools.join(format!("gpg{}", std::env::consts::EXE_SUFFIX));
    let build = Process::new("rustc")
        .args(["--edition", "2024"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/proxy_probe.rs"))
        .arg("-o")
        .arg(&backend)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    for (case, (kind, writes)) in CASES.into_iter().enumerate() {
        for point in 0..=writes {
            let root = crate::test_support::make_temp_dir("shine-f17-kill")
                .await
                .canonicalize()
                .unwrap();
            fs::write(root.join("calls"), "").unwrap();
            fs::write(root.join("shine.config.toml"), "[env]\nTOKEN_SECRET='YQ=='").unwrap();
            setup(&root, kind).await;
            let mut cmd = Process::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", TEST, "--nocapture"])
                .current_dir(&root)
                .env("PATH", &tools)
                .env("TMPDIR", &root)
                .env("TEMP", &root)
                .env("TMP", &root)
                .env("PROXY_TEST_EVENTS", root.join("calls"))
                .env_remove("PROXY_TEST_RESUME")
                .env_remove("PROXY_TEST_FAIL")
                .env("SHINE_F17_CHILD", format!("{case}:{point}"))
                .env("SHINE_CONFIG_DIR", &root)
                .env_remove("SHINE_PRESETS")
                .env("HOME", &root)
                .env("USERPROFILE", &root);
            let mut writer = cmd.spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(15);
            while !root.join("waiting").exists() {
                assert!(
                    writer.try_wait().unwrap().is_none(),
                    "writer exited {kind}/{point}"
                );
                if Instant::now() > deadline {
                    let _ = writer.kill();
                    let _ = writer.wait();
                    panic!("writer stalled {kind}/{point}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            writer.kill().unwrap();
            assert!(!writer.wait().unwrap().success());
            let reader = cmd.output().unwrap();
            assert!(
                reader.status.success()
                    && String::from_utf8_lossy(&reader.stdout).contains("1 passed"),
                "{kind}/{point}: {reader:?}"
            );
            fs::remove_dir_all(root).unwrap();
        }
    }
    fs::remove_dir_all(tools).unwrap();
}
