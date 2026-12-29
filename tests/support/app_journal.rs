use std::{fs, path::Path};

pub(super) fn write_applied_app_journal(root: &Path, dest: &Path) {
    use shine_core::action::{ActionIrV1, DeclarativeActionV1};
    fs::write(dest, "owned").unwrap();
    let ir = ActionIrV1::new(
        "PRIVATE_CANARY",
        vec![DeclarativeActionV1::create_managed_file(
            "copy",
            "app/demo",
            "file",
            dest.to_path_buf(),
            shine_core::install::hash_content(b"owned"),
            false,
        )],
    );
    fs::write(
        root.join("app-operation-journal.toml"),
        toml::to_string(&serde_json::json!({
            "schema_version": 2, "action_ir": ir,
            "actions": [{"action_id": "copy", "state": "applied"}],
            "approval": {
                "schema_version": shine_core::plan::PLAN_APPROVAL_SCHEMA_VERSION,
                "plan_fingerprint": "0".repeat(64), "approved_permissions": []
            }
        }))
        .unwrap(),
    )
    .unwrap();
}
