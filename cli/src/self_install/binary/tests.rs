use super::*;
use crate::test_support::test_config;

async fn make_temp_dir() -> std::path::PathBuf {
    crate::test_support::make_temp_dir("shine-self-install-test").await
}

tokio::task_local! {
    pub(super) static AFTER_COPY: Box<dyn Fn() + Send + Sync>;
}

async fn interrupted_self_install(change: &str) {
    use std::fs;
    let root = make_temp_dir().await;
    let state = root.join("state");
    let alias = change == "alias";
    if alias {
        let original = root.join("original");
        fs::create_dir(&original).unwrap();
        crate::test_support::link_directory(&original, &state);
    } else {
        fs::create_dir(&state).unwrap();
    }
    let dest = root.join("external/shine");
    let settings = "schema_version=2\n";
    fs::write(state.join("config.toml"), settings).unwrap();
    let checkpoint = {
        let state = state.clone();
        let previous = root.join("previous");
        let replace_runtime = change == "runtime";
        move || {
            let lock = state.join("self-install.lock");
            if alias {
                fs::create_dir(&previous).unwrap();
                fs::write(previous.join("config.toml"), settings).unwrap();
                crate::test_support::redirect_directory(&state, &previous);
            } else if replace_runtime {
                fs::rename(&state, &previous).unwrap();
                fs::create_dir(&state).unwrap();
                fs::write(state.join("config.toml"), settings).unwrap();
                fs::rename(previous.join("self-install.lock"), &lock).unwrap();
            } else {
                fs::rename(&lock, &previous).unwrap();
                fs::write(lock, "").unwrap();
            }
        }
    };
    let result = AFTER_COPY
        .scope(
            Box::new(checkpoint),
            handle_self_install(test_config(&state), Some(dest.clone())),
        )
        .await;
    assert!(
        dest.is_file() && root.join("previous").exists(),
        "{result:?}"
    );
    assert!(
        !state.join("self-installed.json").exists(),
        "recorded ownership after replacement: {result:?}"
    );
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        settings
    );
    let error = format!("{:#}", result.unwrap_err());
    assert!(
        error.contains(if change == "lock" {
            "lock changed"
        } else {
            "runtime directory changed"
        }),
        "{error}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn f16_self_install_rechecks_runtime_before_receipt() {
    interrupted_self_install("runtime").await;
}

#[tokio::test]
async fn f16_self_install_rechecks_runtime_alias_before_receipt() {
    interrupted_self_install("alias").await;
}

#[tokio::test]
async fn f16_self_install_rechecks_lock_before_receipt() {
    interrupted_self_install("lock").await;
}

#[cfg(unix)]
#[tokio::test]
async fn privileged_install_passes_only_access_permissions_to_install() {
    use std::os::unix::fs::PermissionsExt;

    let dir = make_temp_dir().await;
    let src = dir.join("source");
    let dest = dir.join("installed shine");
    std::fs::write(&src, b"program").unwrap();
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o4555)).unwrap();
    let mode = privileged_install_mode(&src).unwrap();
    let command = privileged_install_command(&src, &dest, mode).unwrap();
    let mut args = command
        .as_std()
        .get_args()
        .skip_while(|arg| *arg != "install");
    // Exercise the native install utility in the fixture without elevation.
    let status = std::process::Command::new(args.next().unwrap())
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        std::fs::metadata(&dest).unwrap().permissions().mode() & 0o7777,
        0o555
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn privileged_install_rejects_unusable_or_changed_copy_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = make_temp_dir().await;
    let src = dir.join("source");
    let dest = dir.join("shine");
    std::fs::write(&src, b"program").unwrap();
    let set_mode = |mode| {
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o755);
    let approved = privileged_install_mode(&src).unwrap();
    assert_eq!(approved, 0o755);
    for mode in [0o700, 0o550, 0o751, 0o754, 0o715, 0o745] {
        set_mode(mode);
        let err = privileged_install_mode(&src).unwrap_err().to_string();
        assert!(err.contains(&format!("{mode:04o}")) && err.contains("user-writable"));
        assert!(privileged_install_command(&src, &dest, approved).is_err());
    }
    set_mode(0o555);
    let error = privileged_install_command(&src, &dest, approved).unwrap_err();
    assert!(error.to_string().contains("permissions changed"));
    std::fs::remove_file(&src).unwrap();
    assert!(privileged_install_command(&src, &dest, approved).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "current_thread")]
async fn relative_self_install_destination_survives_reload_and_sync() {
    let guard = crate::test_support::env_lock();
    let dir = make_temp_dir().await;
    let state = dir.join("state");
    let work = dir.join("work");
    tokio::fs::create_dir_all(&state).await.unwrap();
    tokio::fs::create_dir_all(&work).await.unwrap();
    std::env::set_current_dir(&work).unwrap();
    // SAFETY: the shared env lock is held for this test.
    unsafe { std::env::set_var("SHINE_CONFIG_DIR", &state) };
    let relative = std::path::PathBuf::from("bin").join(platform::current_executable_name());
    let installed = std::env::current_dir().unwrap().join(&relative);
    handle_self_install(test_config(&state), Some(relative))
        .await
        .unwrap();
    assert!(installed.is_file());
    // Load from another cwd: the recorded installation must retain its identity.
    std::env::set_current_dir(&dir).unwrap();
    let loaded = Config::load_global_runtime_for_dry_run().await.unwrap();
    assert_eq!(
        loaded.self_install_dest.as_deref(),
        Some(installed.as_path())
    );
    let replacement = dir.join("new-binary");
    tokio::fs::write(&replacement, b"new binary").await.unwrap();
    sync_self_install_dest_from(
        &replacement,
        &destination(&loaded, loaded.self_install_dest.clone()).unwrap(),
        &super::super::receipt::lock(&loaded).await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(tokio::fs::read(&installed).await.unwrap(), b"new binary");
    assert!(!state.join("bin").exists());
    // Restore cwd and environment before removing the temporary directory.
    drop(guard);
    tokio::fs::remove_dir_all(dir).await.unwrap();
}

#[tokio::test]
async fn sync_self_install_creates_missing_parent_and_skips_the_current_binary() {
    let dir = make_temp_dir().await;
    let src = dir.join("shine");
    let dest = dir.join("usr/local/bin/shine");
    std::fs::write(&src, b"new").unwrap();

    let installation = super::super::receipt::lock(&test_config(&dir))
        .await
        .unwrap();
    let outcome =
        sync_self_install_dest_from(&src, &OutputPath::new(&dir, &dest).unwrap(), &installation)
            .await
            .unwrap();
    assert!(matches!(outcome, SelfInstallSync::Synced));
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");

    let outcome =
        sync_self_install_dest_from(&src, &OutputPath::new(&dir, &src).unwrap(), &installation)
            .await
            .unwrap();
    assert!(matches!(outcome, SelfInstallSync::AlreadyCurrent));
    drop(installation);
    assert_eq!(std::fs::read(&src).unwrap(), b"new");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sync_warning_preserves_nested_permission_error_and_platform_hint() {
    use std::io::{Error, ErrorKind::PermissionDenied};

    for (dest, cause, expected) in [
        (
            "installed-shine",
            "permission sentinel",
            "installed-shine: copy context: permission sentinel",
        ),
        (
            "installed\nshine\u{1b}",
            "permission\nsentinel\r\t\u{1b}",
            r"installed\nshine\u{1b}: copy context: permission\nsentinel\r\t\u{1b}",
        ),
    ] {
        let error = anyhow::Error::new(Error::new(PermissionDenied, cause)).context("copy context");
        let warning = self_install_sync_warning(std::path::Path::new(dest), &error);
        let prefix = format!("Warning: failed to sync system copy at {expected}");
        assert!(warning.starts_with(&prefix), "{warning:?}");
        assert!(
            !warning.contains(['\n', '\r', '\t', '\u{1b}']),
            "{warning:?}"
        );
        assert_eq!(
            warning.contains("elevated terminal"),
            cfg!(windows),
            "{warning}"
        );
    }
}

#[tokio::test]
async fn sync_output_preserves_warning_stream_and_success_behavior() {
    const CHILD_ROOT: &str = "SHINE_TEST_SELF_SYNC_OUTPUT_ROOT";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = std::path::PathBuf::from(root);
        let src = root.join("source");
        let mut config = test_config(&root);
        let installation = super::super::receipt::lock(&config).await.unwrap();
        config.self_install_dest = Some(root.join("parent-file/shine"));
        // A regular file as parent fails without triggering automatic elevation.
        sync_self_install_dest(&config, &src, &installation).await;
        assert_eq!(
            std::fs::read(root.join("parent-file")).unwrap(),
            b"preserved"
        );
        config.self_install_dest = Some(root.join("installed-shine"));
        sync_self_install_dest(&config, &src, &installation).await;
        assert_eq!(
            std::fs::read(root.join("installed-shine")).unwrap(),
            b"new binary"
        );
        config.self_install_dest = Some(src.clone());
        sync_self_install_dest(&config, &src, &installation).await;
        return;
    }
    let root = make_temp_dir().await;
    let renamed = root.with_extension(if cfg!(unix) {
        "display\nFORGED=path\r\t\u{1b}中文"
    } else {
        "display中文"
    });
    std::fs::rename(&root, &renamed).unwrap();
    let root = renamed;
    std::fs::write(root.join("source"), b"new binary").unwrap();
    std::fs::write(root.join("parent-file"), b"preserved").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "self_install::binary::tests::sync_output_preserves_warning_stream_and_success_behavior", "--nocapture"])
        .env(CHILD_ROOT, &root).env("NO_COLOR", "1").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for stream in [&stdout, &stderr] {
        assert!(!stream.contains(['\r', '\t', '\u{1b}']), "{stream:?}");
        assert!(
            !stream.lines().any(|line| line.starts_with("FORGED=")),
            "{stream:?}"
        );
    }
    assert!(!stdout.contains("Warning:"), "{stdout}");
    assert_eq!(
        stdout.matches("Synced system copy at").count(),
        1,
        "{stdout}"
    );
    assert_eq!(
        stderr
            .matches("Warning: failed to sync system copy at")
            .count(),
        1,
        "{stderr}"
    );
    assert!(
        stderr.contains("failed to create destination dir:"),
        "{stderr}"
    );
    assert!(
        stderr.contains("parent-file: "),
        "missing inner OS error: {stderr}"
    );
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn staged_binary_copy_error_encodes_source_and_preserves_io_error_chain() {
    let root = std::env::temp_dir().join(format!("shine-stage-error-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("missing\nFORGED\r\t\u{1b}");
    let error = install_binary_atomically(
        &source,
        &OutputPath::new(&root, &root.join("shine")).unwrap(),
        &super::super::receipt::lock(&test_config(&root))
            .await
            .unwrap(),
    )
    .unwrap_err();
    assert!(
        error
            .chain()
            .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
    );
    let text = format!("{error:#}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(text.contains(r"missing\nFORGED\r\t\u{1b}"), "{text}");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    assert!(root.join("self-install.lock").is_file());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn self_mirror_install_rechecks_destination_after_waiting_for_lock() {
    let root = make_temp_dir().await;
    let config = test_config(&root);
    let lock = crate::self_install::receipt::lock(&config).await.unwrap();
    let alias = root.join("bin");
    let mirror = root.join("overlay");
    std::fs::create_dir(&mirror).unwrap();
    let pending = handle_self_install(config, Some(alias.join("shine")));
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
            .await
            .is_err()
    );
    std::os::unix::fs::symlink(&mirror, &alias).unwrap();
    drop(lock);
    let error = pending.await.unwrap_err();
    assert!(
        format!("{error:#}").contains("managed mirrors"),
        "{error:#}"
    );
    assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 0);
    assert!(!root.join("config.toml").exists());
    assert!(!root.join("self-installed.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}
