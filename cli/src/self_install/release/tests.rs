use super::*;

#[tokio::test]
async fn f16_upgrade_rechecks_copy_selection_after_waiting_for_uninstall() {
    use std::fs;
    let root = crate::test_support::make_temp_dir("shine-upgrade-selection").await;
    let mut config = Config::new_for_test(&root);
    let path = config.global_config_path();
    let original = "self_install_dest='copy'\n";
    fs::write(&path, original).unwrap();
    config.self_install_dest = Some(root.join("copy"));
    config
        .config_inputs
        .push(crate::config::ConfigInput::capture_sync(&path).unwrap());
    // Stop even the unchanged case at receipt inspection, before network discovery.
    fs::write(
        root.join("self-installed.json"),
        r#"{"version":0,"copies":[]}"#,
    )
    .unwrap();
    for next in [original, "", "self_install_dest='other'\n"] {
        fs::write(&path, original).unwrap();
        let uninstall = super::super::receipt::lock(&config).await.unwrap();
        let mut upgrade = Box::pin(handle_self_upgrade(&config, None));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut upgrade)
                .await
                .is_err()
        );
        fs::write(&path, next).unwrap();
        drop(uninstall);
        let error = format!("{:#}", upgrade.await.unwrap_err());
        let expected = if next == original {
            "unsupported self-install receipt"
        } else {
            "configuration changed"
        };
        assert!(error.contains(expected), "{next:?}: {error}");
        assert!(!root.join("copy").exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn format_self_upgrade_message_handles_stable_transitions() {
    for (previous, installed) in [
        ("0.21.3", "0.21.4"),
        ("2.5.0", "2.5.0"),
        ("2.5.0", "2.4.0"),
        ("2.6.0-preview+abc123", "2.5.0"),
    ] {
        assert_eq!(
            format_self_upgrade_message(
                ReleaseChannel::Stable,
                previous,
                installed,
                &format!("v{installed}"),
            ),
            format!("Installed shine {installed} over {previous}."),
        );
    }
}

#[test]
fn format_self_upgrade_message_handles_preview_transitions() {
    for (previous, installed, expected) in [
        (
            "0.21.3",
            "1.0.0-preview",
            "Installed shine preview 1.0.0-preview over stable 0.21.3 (preview).",
        ),
        (
            "1.0.0-preview",
            "1.0.1-preview",
            "Updated shine preview from 1.0.0-preview to 1.0.1-preview (preview).",
        ),
        (
            "3.0.0-rc.1.preview",
            "3.0.0-rc.2.preview",
            "Updated shine preview from 3.0.0-rc.1.preview to 3.0.0-rc.2.preview (preview).",
        ),
        (
            "3.0.0-rc.1",
            "3.0.0-rc.1.preview",
            "Installed shine preview 3.0.0-rc.1.preview over 3.0.0-rc.1 (preview).",
        ),
    ] {
        assert_eq!(
            format_self_upgrade_message(ReleaseChannel::Preview, previous, installed, "preview"),
            expected
        );
    }
}
