//! End-to-end migration using only disposable homes, runtimes and synthetic data.
use super::{Fixture, upgrade_tree_state};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "app_journal.rs"]
mod app_journal;

const PARENT_PROJECT: &str = "gpg_key_id='parent'\n";
const PARENT_WORKSPACE: &str = "version=1\n[env]\nfiles=['parent.toml']\n";

fn fixture() -> Fixture {
    let f = Fixture::new();
    // Simulate a temporary directory inside another project. Both discovery
    // walks must stay within this fixture even if their local guards regress.
    fs::write(f.0.join("shine.config.toml"), PARENT_PROJECT).unwrap();
    fs::write(f.0.join("shine.workspace.toml"), PARENT_WORKSPACE).unwrap();
    let work = f.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("shine.config.toml"), "# local project\n").unwrap();
    fs::write(work.join("shine.workspace.toml"), "version=2\n").unwrap();
    f
}

fn command(f: &Fixture, binary: &Path) -> Command {
    let mut command = f.configure(Command::new(binary));
    command
        .current_dir(f.0.join("work"))
        .env_remove("SUDO_USER")
        .env("XDG_CONFIG_HOME", f.0.join("home/.config"))
        .env("PATH", f.0.join("tools"))
        .env("NO_COLOR", "1");
    command
}

#[test]
fn f18_maintenance_uses_the_fixture_config_home() {
    let f = fixture();
    let cmd = command(&f, Path::new(CURRENT));
    let xdg = cmd
        .get_envs()
        .find(|(key, _)| *key == "XDG_CONFIG_HOME")
        .and_then(|(_, value)| value);
    assert_eq!(xdg, Some(f.0.join("home/.config").as_os_str()));
}

fn run(f: &Fixture, binary: &Path, root: &Path, args: &[&str], code: i32) -> String {
    let output = command(f, binary)
        .arg("--config-dir")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(code), "{args:?}: {text}");
    assert_eq!(
        fs::read_to_string(f.0.join("shine.config.toml")).unwrap(),
        PARENT_PROJECT,
        "{args:?}"
    );
    assert_eq!(
        fs::read_to_string(f.0.join("shine.workspace.toml")).unwrap(),
        PARENT_WORKSPACE,
        "{args:?}"
    );
    assert!(!text.contains("PRIVATE_CANARY"), "{args:?}: {text}");
    text
}

const CURRENT: &str = env!("CARGO_BIN_EXE_shine");

fn table(path: &Path) -> toml::Table {
    fs::read_to_string(path).unwrap().parse().unwrap()
}

#[test]
fn f18_in_place_upgrade_preserves_pending_work_until_recovery() {
    upgrade(None);
}

#[test]
#[ignore = "set SHINE_TEST_V2142 to an independently built, trusted v2.14.2 binary"]
fn f18_in_place_upgrade_from_v2142() {
    let binary = PathBuf::from(std::env::var_os("SHINE_TEST_V2142").unwrap());
    assert!(binary.is_absolute());
    upgrade(Some(&binary));
}

fn upgrade(old: Option<&Path>) {
    let f = fixture();
    let root = f.0.join("old state");
    fs::create_dir(&root).unwrap();
    let user = root.join("config.toml");
    let work = f.0.join("work");
    let project = work.join("shine.config.toml");
    let workspace = work.join("chosen.toml");
    let other = work.join("shine.workspace.toml");
    let legacy = "[[env_proxy]]\ncommand='demo'\nwith=['KEY']\nenabled=false\n";
    fs::write(
        &user,
        format!("schema_version=1\n[env]\nKEY='PRIVATE_CANARY'\n{legacy}"),
    )
    .unwrap();
    if let Some(binary) = old {
        // Only the user schema upgrade comes from 2.14.2. The project, workspace
        // and interrupted operation below are independent synthetic inputs.
        run(&f, binary, &root, &["state", "migrate"], 0);
        let config = table(&user);
        assert_eq!(config["schema_version"].as_integer(), Some(2));
    }
    let before_user = fs::read(&user).unwrap();
    fs::write(
        &project,
        format!("gpg_key_id='team'\npresets_dir='missing'\n[env]\nKEY_SECRET='gpg:PRIVATE_CANARY'\n{legacy}"),
    )
    .unwrap();
    let initial = "version=1\n[env]\nfiles=['base.toml']\n[env.encryption]\nrecipient='team'\n";
    fs::write(&other, initial).unwrap();
    fs::write(&workspace, initial).unwrap();
    let dest = f.0.join("home/managed");
    let journal = root.join("app-operation-journal.toml");
    app_journal::write_applied_app_journal(&root, &dest);
    let original = fs::read(&journal).unwrap();
    fs::write(&dest, "user change").unwrap();
    let current = |args: &[&str], code| run(&f, Path::new(CURRENT), &root, args, code);
    let check = || current(&["state", "check"], 0);
    let migrate = |preview, code| {
        let mut args = vec!["state", "migrate", "--workspace", "chosen.toml"];
        if preview {
            args.push("--dry-run");
        }
        current(&args, code)
    };
    assert!(check().contains("App files: journal found, recovery blocked"));
    let blocked = upgrade_tree_state(&f.0);
    for preview in [true, false] {
        assert!(migrate(preview, 1).contains("shine app recover"));
        assert_eq!(upgrade_tree_state(&f.0), blocked);
    }
    let conflict = current(&["app", "recover", "--yes"], 1);
    assert!(!conflict.contains("shine state migrate"), "{conflict}");
    assert!(
        conflict.contains("app_recovery_user_modified"),
        "{conflict}"
    );
    assert!(
        conflict.contains("app_recovery_journal_preserved"),
        "{conflict}"
    );
    assert_eq!(fs::read(&journal).unwrap(), original);
    assert_eq!(fs::read(&dest).unwrap(), b"user change");
    fs::write(&dest, "owned").unwrap();
    assert!(check().contains("App files: journal found, ready for review"));
    assert!(current(&["app", "recover"], 1).contains("approval requires"));
    assert_eq!(fs::read(&journal).unwrap(), original);
    assert_eq!(fs::read(&user).unwrap(), before_user);
    assert!(current(&["app", "recover", "--yes"], 0).contains("rolled back 1"));
    assert!(!journal.exists() && !dest.exists());
    assert_eq!(check().matches(": no journal").count(), 4);
    let ready = upgrade_tree_state(&f.0);
    assert!(migrate(true, 0).contains("explicitly rebind"));
    assert_eq!(upgrade_tree_state(&f.0), ready);
    migrate(false, 0);
    let edited = fs::read_to_string(&project).unwrap();
    assert!(edited.contains("gpg_recipients") && edited.contains(legacy));
    assert!(edited.contains("presets_dir='missing'"));
    assert_eq!(
        table(&project)["env"]["KEY_SECRET"].as_str(),
        Some("gpg:PRIVATE_CANARY")
    );
    assert_eq!(fs::read_to_string(&other).unwrap(), initial);
    let workspace = table(&workspace);
    assert_eq!(workspace["version"].as_integer(), Some(2));
    assert_eq!(
        workspace["env"]["encryption"]["gpg_recipients"][0].as_str(),
        Some("team")
    );
    let config = table(&user);
    assert_eq!(config["schema_version"].as_integer(), Some(3));
    assert_eq!(config["env"]["KEY"].as_str(), Some("PRIVATE_CANARY"));
    assert_eq!(config["env_proxy"][0]["enabled"].as_bool(), Some(false));
    let complete = upgrade_tree_state(&f.0);
    migrate(false, 0);
    assert_eq!(upgrade_tree_state(&f.0), complete);
    assert_eq!(check().matches(": no journal").count(), 4);
    // Check the project ciphertext's provenance without invoking a backend.
    let explanation = current(&["env", "explain", "KEY_SECRET"], 0);
    assert!(
        explanation.contains("Value source: project config"),
        "{explanation}"
    );
    if let Some(binary) = old {
        // Includes both the selected and the nearest workspace.
        let inputs = upgrade_tree_state(&work);
        let preview = |code| {
            let text = run(&f, binary, &root, &["state", "migrate", "--dry-run"], code);
            assert_eq!(upgrade_tree_state(&work), inputs);
            text
        };
        // A schema 3 runtime requires a matching program. The 2.x reader must stop
        // before changing either the migrated runtime or either workspace.
        let migrated = upgrade_tree_state(&root);
        assert!(preview(1).contains("runtime schema 3 is newer"));
        assert_eq!(upgrade_tree_state(&root), migrated);
        // Preserve the migrated runtime as a unit. Only the disposable copy of the
        // user settings gets a new binding. Neither launcher is executed.
        let backup = f.0.join("backup");
        fs::rename(&root, &backup).unwrap();
        fs::create_dir(&root).unwrap();
        fs::copy(backup.join("config.toml"), &user).unwrap();
        install_fixture(&f, &root, &inert_target(&f), "disabled by project and user");
        assert_eq!(upgrade_tree_state(&work), inputs);
        assert!(preview(1).contains("Failed to parse global config file"));
        fs::rename(&root, f.0.join("bound")).unwrap();
        // Restore the fixture's complete pre-migration configuration, not just
        // the old schema number. No program should touch the schema 3 backup.
        fs::create_dir(&root).unwrap();
        fs::write(&user, &before_user).unwrap();
        assert_eq!(upgrade_tree_state(&work), inputs);
        preview(0);
        assert_eq!(upgrade_tree_state(&backup), migrated);
    }
    assert!(!f.0.join("state").exists());
}

fn inert_target(f: &Fixture) -> PathBuf {
    let tools = f.0.join("tools");
    fs::create_dir(&tools).unwrap();
    let target = tools.join(if cfg!(windows) { "demo.exe" } else { "demo" });
    fs::write(&target, "inert fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    target
}

fn install_fixture(f: &Fixture, root: &Path, target: &Path, status: &str) -> String {
    run(
        f,
        Path::new(CURRENT),
        root,
        &[
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "KEY",
            "--expect-target",
            target.to_str().unwrap(),
        ],
        0,
    );
    let sh = fs::read_to_string(root.join("bin/demo")).unwrap();
    assert!(
        sh.contains(&shine_core::shell_quote::posix_single_quote(
            root.to_str().unwrap()
        )),
        "{sh}"
    );
    #[cfg(windows)]
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let encoded = STANDARD.encode(root.to_str().unwrap());
        for name in ["bin/demo.cmd", "bin/demo.ps1"] {
            assert!(
                fs::read_to_string(root.join(name))
                    .unwrap()
                    .contains(&encoded)
            );
        }
    }
    let manifest = table(&root.join("proxy-manifest.toml"));
    let receipt = &manifest["entries"]["demo"];
    assert_eq!(receipt["format"].as_str(), Some("bound-v1"));
    assert_eq!(receipt["target"].as_str(), target.to_str());
    // Listing verifies the grant, receipt and complete launcher set without running it.
    let list = run(f, Path::new(CURRENT), root, &["env", "proxy", "list"], 0);
    let expected = format!("demo: KEY ({status})");
    assert!(list.lines().any(|line| line == expected), "{list}");
    let user = table(&root.join("config.toml"));
    assert_eq!(user["env"]["KEY"].as_str(), Some("PRIVATE_CANARY"));
    user["env_proxy"][0]["grant_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn f18_manual_move_rebuilds_launchers_and_keeps_old_evidence_together() {
    let f = fixture();
    let old = f.0.join("old state");
    let new = f.0.join("new state");
    let target = inert_target(&f);
    let run = |root: &Path, args: &[&str]| run(&f, Path::new(CURRENT), root, args, 0);
    fs::create_dir(&old).unwrap();
    fs::write(
        old.join("config.toml"),
        "schema_version=2\n[env]\nKEY='PRIVATE_CANARY'\n",
    )
    .unwrap();
    let first = install_fixture(&f, &old, &target, "enabled, source inherit");
    assert_eq!(
        run(&old, &["state", "check"])
            .matches(": no journal")
            .count(),
        4
    );
    run(&old, &["env", "proxy", "uninstall", "demo"]);
    for name in ["bin/demo", "bin/demo.cmd", "bin/demo.ps1"] {
        assert_eq!(
            fs::symlink_metadata(old.join(name)).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }
    let user = table(&old.join("config.toml"));
    assert!(!user.contains_key("env_proxy"));
    let manifest = table(&old.join("proxy-manifest.toml"));
    assert!(manifest["entries"].as_table().unwrap().is_empty());
    assert_eq!(user["env"]["KEY"].as_str(), Some("PRIVATE_CANARY"));
    // Opaque stand-ins for old files that a move must leave together. No
    // command opens them as credentials or uses them to authorize a write.
    let retained_files = [
        "app-secret-manifest.json",
        "app-secret-fingerprint.key",
        "personal.backup",
    ];
    for name in retained_files {
        fs::write(old.join(name), "PRIVATE_CANARY").unwrap();
    }
    let retained = upgrade_tree_state(&old);
    // Transfer a reviewed setting only. Never execute either launcher.
    fs::create_dir(&new).unwrap();
    fs::write(
        new.join("config.toml"),
        format!("schema_version=2\n[env]\nKEY={}\n", user["env"]["KEY"]),
    )
    .unwrap();
    run(&new, &["state", "migrate", "--dry-run"]);
    run(&new, &["state", "migrate"]);
    assert!(!new.join("proxy-manifest.toml").exists());
    assert_eq!(
        table(&new.join("config.toml"))["env"]["KEY"],
        user["env"]["KEY"]
    );
    assert_ne!(
        install_fixture(&f, &new, &target, "enabled, source inherit"),
        first
    );
    assert_eq!(
        run(&new, &["state", "check"])
            .matches(": no journal")
            .count(),
        4
    );
    for name in retained_files {
        assert!(!new.join(name).exists());
    }
    assert_eq!(upgrade_tree_state(&old), retained);
    assert!(!f.0.join("state").exists());
}
