use super::*;

fn reviewed_edit(logical: &str, physical_path: PathBuf, layer: &str) -> PresetMigrationEdit {
    PresetMigrationEdit {
        logical_path: logical.into(),
        physical_path,
        source_layer: layer.into(),
        operations: Vec::new(),
        original: b"reviewed".to_vec(),
        candidate: Some(b"candidate".to_vec()),
    }
}

async fn assert_file_bytes(path: &Path, expected: &[u8]) {
    let actual = tokio::fs::read(path).await.unwrap();
    assert_eq!(actual, expected, "{}", path.display());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn migration_rechecks_shadowed_and_new_members_at_both_boundaries() {
    let guard = crate::test_support::env_lock();
    let root = crate::test_support::make_temp_dir("shine-migration-apply-boundary").await;
    let state = root.join("state");
    let base = state.join("presets");
    let overlay = root.join("overlay");
    let logical = "app/demo/shine.toml";
    for (dir, contents) in [(&base, "shadowed"), (&overlay, "reviewed")] {
        tokio::fs::create_dir_all(dir.join("app/demo"))
            .await
            .unwrap();
        tokio::fs::write(dir.join(logical), contents).await.unwrap();
    }
    // SAFETY: env_lock serializes process-global discovery and restores the previous environment.
    unsafe {
        std::env::set_var("SHINE_CONFIG_DIR", &state);
    }
    std::env::set_current_dir(&root).unwrap();
    tokio::fs::write(
        state.join("config.toml"),
        "presets_overlay_dir='../overlay'",
    )
    .await
    .unwrap();
    let inputs = migration_inputs(None).await.unwrap();
    let edits = [reviewed_edit(logical, overlay.join(logical), "overlay")];
    let sources = ReviewedSources::new(None, &inputs.snapshot, None, &edits);
    let added = overlay.join("app/demo/added");
    tokio::fs::write(&added, b"new").await.unwrap();
    assert!(create_backup_set(&state, &edits, &sources).await.is_err());
    assert!(!state.join("preset-migration-backups").exists());
    tokio::fs::remove_file(&added).await.unwrap();
    let backup = create_backup_set(&root.join("state"), &edits, &sources)
        .await
        .unwrap();
    assert!(backup.join("manifest.toml").is_file());
    assert_file_bytes(&backup.join(logical), b"reviewed").await;
    tokio::fs::write(&added, b"new after backup").await.unwrap();
    assert!(apply_edits(&edits, &sources).await.is_err());
    assert_file_bytes(&overlay.join(logical), b"reviewed").await;
    tokio::fs::remove_file(added).await.unwrap();
    tokio::fs::write(base.join(logical), b"changed after backup")
        .await
        .unwrap();
    let error = apply_edits(&edits, &sources).await.unwrap_err();
    assert_eq!(error.to_string(), "Preset source changed after review");
    assert_file_bytes(&overlay.join(logical), b"reviewed").await;
    assert_file_bytes(&base.join(logical), b"changed after backup").await;
    assert_file_bytes(&backup.join(logical), b"reviewed").await;
    drop(guard);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn migration_retains_per_file_recheck_and_stops_before_later_edits() {
    let root = crate::test_support::make_temp_dir("shine-migration-apply-boundary").await;
    let edits = ["first", "second"]
        .map(|name| reviewed_edit(&format!("app/demo/{name}"), root.join(name), "external"));
    for edit in &edits {
        tokio::fs::write(&edit.physical_path, &edit.original)
            .await
            .unwrap();
    }
    // The final per-file check remains a separate guard even after the captured-source check.
    tokio::fs::write(&edits[0].physical_path, b"replacement")
        .await
        .unwrap();
    let error = write_reviewed_edits(&root, &edits).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Preset source changed after review: app/demo/first"
    );
    assert_file_bytes(&edits[0].physical_path, b"replacement").await;
    assert_file_bytes(&edits[1].physical_path, b"reviewed").await;
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[test]
fn migration_observations_include_shadowed_base_files() {
    let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::External)
        .base_root("/base")
        .file("app/demo/shine.toml", b"base metadata".to_vec())
        .file("app/demo/config.toml", b"base payload".to_vec())
        .overlay_root("/overlay")
        .overlay_file("app/demo/shine.toml", b"overlay metadata".to_vec())
        .build();
    let edits = vec![PresetMigrationEdit {
        logical_path: "app/demo/shine.toml".to_string(),
        physical_path: PathBuf::from("/overlay/app/demo/shine.toml"),
        source_layer: "overlay".to_string(),
        operations: Vec::new(),
        original: b"overlay metadata".to_vec(),
        candidate: None,
    }];

    let reviewed = ReviewedSources::new(None, &snapshot, None, &edits);
    let observations: Vec<_> = reviewed
        .members(&snapshot)
        .map(|(_, file)| file.bytes.as_slice())
        .collect();
    assert_eq!(
        observations,
        [
            b"base payload".as_slice(),
            b"base metadata",
            b"overlay metadata"
        ]
    );
}
