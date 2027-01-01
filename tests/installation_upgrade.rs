//! Generate installation evidence with the real, explicitly supplied 2.14.2 CLI.
#[path = "support/upgrade_case.rs"]
mod fixture;

use fixture::{CURRENT, Case};
use shine_core::{
    install::AppManifest,
    runtime::{ExternalShellMode, ShellManifest},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const USER: &str = "runtime/config.toml";
const PROJECT: &str = "project/shine.config.toml";
const APP: &str = "runtime/app-manifest.toml";
const SHELL: &str = "runtime/shell-manifest.toml";
const TRUST: &str = "runtime/trust.toml";
const SNAPSHOT: &str = "runtime/installed/shell/demo";
const SOURCE: &str = "runtime/presets/shell/demo";

impl Case {
    fn installation() -> (Self, &'static Path) {
        static OLD: OnceLock<PathBuf> = OnceLock::new();
        let case = Case::new();
        let old = OLD.get_or_init(|| case.old_cli());
        case.check_scopes(old);
        case.check_scopes(Path::new(CURRENT));
        case.invoke(old, &["state", "migrate"], 0);
        assert_eq!(
            case.table(USER)["last_cleared_schema_version"].as_integer(),
            Some(2)
        );
        (case, old)
    }

    fn invoke(&self, binary: &Path, args: &[&str], code: i32) -> String {
        let (out, err) = self.run(self.command(binary, false).args(args), code);
        format!("{out}{err}")
    }

    fn current(&self, args: &[&str], code: i32) -> String {
        self.invoke(Path::new(CURRENT), args, code)
    }

    fn bytes(&self, path: &str) -> Vec<u8> {
        fs::read(self.0.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn shell(&self) -> ShellManifest {
        toml::from_str(&fs::read_to_string(self.0.join(SHELL)).unwrap()).unwrap()
    }

    fn app_source(&self, root: &str, value: &str) {
        let dir = format!("{root}/app/demo");
        fs::create_dir_all(self.0.join(&dir)).unwrap();
        self.write(
            &format!("{dir}/shine.toml"),
            "metadata_schema_version=2\ndest='~/managed'\n[[files]]\nsource='data'\n",
        );
        self.write(&format!("{dir}/data"), value);
    }

    fn launcher_paths(&self, name: &str) -> Vec<PathBuf> {
        let suffixes: &[&str] = if cfg!(windows) {
            &[".cmd", ".ps1"]
        } else {
            &[""]
        };
        suffixes
            .iter()
            .map(|ext| self.0.join(format!("runtime/bin/{name}{ext}")))
            .collect()
    }

    fn launchers(&self, name: &str) -> Vec<Vec<u8>> {
        self.launcher_paths(name)
            .into_iter()
            .map(|file| fs::read(file).unwrap())
            .collect()
    }

    fn removed(&self, manifest: &str) {
        if self.0.join(manifest).exists() {
            assert!(
                self.table(manifest)["entries"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        }
        if manifest == SHELL {
            for path in self.launcher_paths("run") {
                assert_eq!(
                    fs::symlink_metadata(path).unwrap_err().kind(),
                    std::io::ErrorKind::NotFound
                );
            }
        }
    }
}

const APP_DEST: &str = "home/managed/data";
const APP_BACKUP: &str = "home/managed/data.shine.bak";

fn old_app() -> Case {
    let (case, old) = Case::installation();
    case.app_source("runtime/presets", "managed");
    fs::create_dir(case.0.join("home/managed")).unwrap();
    case.write(APP_DEST, "original");
    case.invoke(old, &["install", "app/demo", "--yes"], 0);
    let manifest: AppManifest =
        toml::from_str(&fs::read_to_string(case.0.join(APP)).unwrap()).unwrap();
    assert_eq!(manifest.entries.len(), 1);
    let entry = &manifest.entries[0];
    assert_eq!(entry.source, "app/demo/data");
    assert_eq!(entry.destination, case.0.join(APP_DEST));
    assert_eq!(entry.backup.as_ref(), Some(&case.0.join(APP_BACKUP)));
    assert_eq!(case.bytes(APP_DEST), b"managed");
    assert_eq!(case.bytes(APP_BACKUP), b"original");
    case
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h08_old_app_preserves_user_edits_and_restores_the_original_backup() {
    let case = old_app();
    let (dest, backup) = (APP_DEST, APP_BACKUP);
    let receipt = case.bytes(APP);
    fs::rename(
        case.0.join("runtime/presets/app/demo"),
        case.0.join("offline"),
    )
    .unwrap();
    case.write(dest, "user edit");
    let uninstall = ["uninstall", "app/demo", "--yes"];
    let blocked = case.current(&uninstall, 1);
    assert!(blocked.contains("Uninstall incomplete"), "{blocked}");
    assert_eq!(case.bytes(dest), b"user edit");
    assert_eq!(case.bytes(backup), b"original");
    assert_eq!(case.bytes(APP), receipt);
    case.write(dest, "managed");
    case.current(&uninstall, 0);
    assert_eq!(case.bytes(dest), b"original");
    assert!(!case.0.join(backup).exists());
    case.removed(APP);
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h08_missing_old_app_rebuild_keeps_the_original_backup_through_uninstall() {
    let case = old_app();
    fs::remove_file(case.0.join(APP_DEST)).unwrap();
    case.app_source("runtime/presets", "updated");
    case.current(&["upgrade", "app/demo", "--yes"], 0);
    let manifest: AppManifest = toml::from_slice(&case.bytes(APP)).unwrap();
    let entry = manifest.find_by_source("app/demo/data").unwrap();
    assert_eq!(entry.backup, Some(case.0.join(APP_BACKUP)));
    assert_eq!(case.bytes(APP_DEST), b"updated");
    assert_eq!(case.bytes(APP_BACKUP), b"original");
    assert!(!case.0.join("runtime/app-operation-journal.toml").exists());
    case.current(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(case.bytes(APP_DEST), b"original");
    assert!(!case.0.join(APP_BACKUP).exists());
    case.removed(APP);
}

const GRANT: &[&str] = &["trust", "grant", "shell/demo/run", "--yes"];
const INSTALL: &[&str] = &["install", "shell/demo/run", "--yes"];
const RUN: &str = "runtime/presets/shell/demo/run.ts";
const INSTALLED: &str = "runtime/installed/shell/demo/run.ts";

fn old_snapshot() -> Case {
    let (case, old) = Case::installation();
    fs::create_dir_all(case.0.join(SOURCE)).unwrap();
    case.write(
        &format!("{SOURCE}/shine.toml"),
        "metadata_schema_version=2\n[[files]]\nsource='run.ts'\ntarget='run'\nruntime='bun'\n",
    );
    case.write(RUN, "// reviewed version one\n");
    case.invoke(old, GRANT, 0);
    case.invoke(old, INSTALL, 0);
    let manifest = case.shell();
    let entry = &manifest.entries[0];
    assert_eq!(entry.mode, ExternalShellMode::Snapshot);
    assert!(entry.snapshot_digest.is_none());
    assert_eq!(case.bytes(INSTALLED), case.bytes(RUN));
    case
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h09_offline_uninstall_keeps_an_unverified_legacy_snapshot() {
    let case = old_snapshot();
    fs::rename(case.0.join(SOURCE), case.0.join("offline")).unwrap();
    let snapshot = case.bytes(INSTALLED);
    let meta = case.bytes(&format!("{SNAPSHOT}/shine.toml"));
    case.write(&format!("{SNAPSHOT}/notes"), "personal");
    // The owned launcher can be removed. The unverified tree is outside
    // the removal transaction, including files added after installation.
    let out = case.current(&["uninstall", "shell/demo", "--yes"], 0);
    assert!(out.contains("shell_snapshot_unverified"), "{out}");
    case.removed(SHELL);
    assert_eq!(case.bytes(INSTALLED), snapshot);
    assert_eq!(case.bytes(&format!("{SNAPSHOT}/shine.toml")), meta);
    assert_eq!(case.bytes(&format!("{SNAPSHOT}/notes")), b"personal");
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h09_unverified_snapshot_requires_review_and_a_fresh_installation() {
    let case = old_snapshot();
    let evidence = || {
        (
            case.bytes(SHELL),
            case.bytes(TRUST),
            case.launchers("run"),
            case.bytes(INSTALLED),
        )
    };
    let before = evidence();
    case.write(RUN, "// reviewed version two\n");
    let blocked = case.current(&["upgrade", "shell/demo", "--yes"], 1);
    assert!(blocked.contains("shell_snapshot_unverified"), "{blocked}");
    assert!(evidence() == before);
    fs::rename(case.0.join(SNAPSHOT), case.0.join("saved")).unwrap();
    let denied = case.current(INSTALL, 1);
    assert!(
        denied.contains("shell_external_code_not_allowed"),
        "{denied}"
    );
    assert!(!case.0.join(SNAPSHOT).exists());
    assert!(
        case.bytes(SHELL) == before.0
            && case.bytes(TRUST) == before.1
            && case.launchers("run") == before.2
    );
    case.current(GRANT, 0);
    let unapproved = case.current(&["install", "shell/demo/run"], 1);
    assert!(unapproved.contains("approval requires"), "{unapproved}");
    assert!(!case.0.join(SNAPSHOT).exists());
    assert!(case.bytes(SHELL) == before.0 && case.launchers("run") == before.2);
    case.current(INSTALL, 0);
    assert!(case.shell().entries[0].snapshot_digest.is_some());
    assert_eq!(case.bytes(INSTALLED), case.bytes(RUN));
    fs::rename(case.0.join(SOURCE), case.0.join("offline")).unwrap();
    case.current(&["uninstall", "shell/demo", "--yes"], 0);
    case.removed(SHELL);
    assert!(!case.0.join(SNAPSHOT).exists());
    assert_eq!(case.bytes("saved/run.ts"), b"// reviewed version one\n");
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h11_saved_user_source_replaces_project_selection_without_claiming_the_cache() {
    let (case, old) = Case::installation();
    for (root, value) in [
        ("runtime/presets", "runtime"),
        ("user-source", "user"),
        ("project/source", "project"),
        ("override", "invocation"),
    ] {
        case.app_source(root, value);
    }
    let user = case.0.join("user-source");
    case.invoke(old, &["preset", "link", user.to_str().unwrap()], 0);
    assert!(
        same_file::is_same_file(case.table(USER)["presets_dir"].as_str().unwrap(), &user).unwrap()
    );
    case.write(PROJECT, "presets_dir='source'\ngpg_key_id='team'\n");
    let dest = "home/managed/data";
    let backup = "home/managed/data.shine.bak";
    fs::create_dir(case.0.join("home/managed")).unwrap();
    case.write(dest, "personal");
    case.write("runtime/presets/app/demo/notes", "local");
    let install = |binary: &Path, project, override_source, expected: &str| {
        let mut command = case.command(binary, project);
        if override_source {
            command.env("SHINE_PRESETS", case.0.join("override"));
        }
        case.run(command.args(["install", "app/demo", "--yes"]), 0);
        assert_eq!(case.bytes(dest), expected.as_bytes());
        assert_eq!(case.bytes(backup), b"personal");
    };
    let uninstall = || {
        case.current(&["app", "uninstall", "--yes"], 0);
        case.removed(APP);
        assert_eq!(case.bytes(dest), b"personal");
        assert!(!case.0.join(backup).exists());
        assert_eq!(case.bytes("runtime/presets/app/demo/notes"), b"local");
        assert_eq!(case.bytes("runtime/presets/app/demo/data"), b"runtime");
    };

    install(old, false, false, "runtime");
    uninstall();
    install(old, true, false, "project");
    let receipt = case.bytes(APP);
    let user_config = case.bytes(USER);
    let project = case.bytes(PROJECT);
    let migrate = |args: &[&str], expected: &[u8]| {
        case.run(case.command(Path::new(CURRENT), true).args(args), 0);
        assert!(case.bytes(USER) == expected);
        assert_eq!(case.bytes(APP), receipt);
        assert_eq!(case.bytes(dest), b"project");
        assert_eq!(case.bytes(backup), b"personal");
    };
    migrate(&["state", "migrate", "--dry-run"], &user_config);
    assert_eq!(case.bytes(PROJECT), project);
    let upgraded = fixture::migrated_config(&user_config);
    migrate(&["state", "migrate"], &upgraded);
    let migrated = case.table(PROJECT);
    assert_eq!(migrated["presets_dir"].as_str(), Some("source"));
    assert_eq!(migrated["gpg_recipients"][0].as_str(), Some("team"));
    let done = case.bytes(PROJECT);
    migrate(&["state", "migrate"], &upgraded);
    assert_eq!(case.bytes(PROJECT), done);
    uninstall();

    let current = Path::new(CURRENT);
    install(current, true, false, "user");
    uninstall();
    install(current, true, true, "invocation");
    uninstall();
    case.current(&["preset", "unlink"], 0);
    install(current, true, false, "runtime");
    uninstall();
    assert_eq!(case.bytes(PROJECT), done);
    assert_eq!(case.bytes("user-source/app/demo/data"), b"user");
    assert_eq!(case.bytes("project/source/app/demo/data"), b"project");
    assert_eq!(case.bytes("override/app/demo/data"), b"invocation");
}

const LIVE: [&str; 3] = ["plainbun", "livebun", "livenative"];

fn live_sources(case: &Case) {
    fs::create_dir_all(case.0.join(SOURCE)).unwrap();
    let mut user = case.table(USER);
    user.insert("external_shell_mode".into(), "live".into());
    let env = user["env"].as_table_mut().unwrap();
    env.insert("TOKEN".into(), "user".into());
    env.insert("VALUE".into(), "shared".into());
    case.write(USER, &user.to_string());
    case.write(PROJECT, "[env]\nTOKEN='project'\nVALUE='project-render'\n");
    fs::create_dir(case.0.join("other")).unwrap();
    case.write(
        "other/config.toml",
        "schema_version=2\n[env]\nTOKEN='wrong'\nVALUE='wrong-render'\n",
    );
    let mut metadata = String::from(
        "[permission_defaults]\nschema_version=2\nopaque_code='unrestricted'\nenvironment=[{name='TOKEN',sensitivity='plain'},{name='VALUE',sensitivity='plain'}]\n",
    );
    for (name, marker) in [("plainbun", "plain"), ("livebun", "@@VALUE@@")] {
        metadata.push_str(&format!("[[files]]\nsource='{name}.ts'\ntarget='{name}'\nruntime='bun'\nenv=[{{source='TOKEN',target='ALIAS',sensitivity='plain'}}]\n"));
        if name == "livebun" {
            metadata.push_str("transforms=['template']\n");
        }
        case.write(&format!("{SOURCE}/{name}.ts"), &format!(
            "if (process.env.TOKEN || process.env.VALUE) process.exit(42);\nconsole.log('{marker}', process.env.ALIAS, process.argv[2]);\n"));
    }
    #[cfg(unix)]
    let (file, script) = (
        "native.sh",
        "#!/bin/sh\nprintf '%s %s\\n' '@@VALUE@@' \"$1\"\n",
    );
    #[cfg(windows)]
    let (file, script) = ("native.ps1", "Write-Output ('@@VALUE@@ ' + $args[0])\n");
    metadata.push_str(&format!(
        "[[files]]\nsource='{file}'\ntarget='livenative'\ntransforms=['template']\n"
    ));
    case.write(&format!("{SOURCE}/shine.toml"), &metadata);
    case.write(&format!("{SOURCE}/{file}"), script);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            case.0.join(SOURCE).join(file),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("/bin/bash", case.0.join("tools/bash")).unwrap();
    }
    let exe = format!("bun{}", std::env::consts::EXE_SUFFIX);
    let bun = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&exe))
        .find(|p| p.is_file())
        .expect("put the repository Bun toolchain on PATH");
    let copy = case.0.join("tools").join(exe);
    fs::copy(bun, &copy).unwrap();
    let (version, _) = case.run(
        case.command(&copy, false)
            .env("DO_NOT_TRACK", "1")
            .arg("--version"),
        0,
    );
    let mise: toml::Table = include_str!("../mise.toml").parse().unwrap();
    assert_eq!(
        version.trim(),
        mise["tools"]["bun"].as_str().unwrap(),
        "use the Bun version pinned in mise.toml"
    );
    eprintln!("Bun {}", version.trim());
}

fn verify_live(case: &Case, upgraded: bool) {
    let manifest = case.shell();
    assert_eq!(manifest.schema_version, if upgraded { 3 } else { 2 });
    let entries = &manifest.entries;
    assert_eq!(entries.len(), LIVE.len());
    for name in LIVE {
        let entry = entries.iter().find(|e| e.command == name).unwrap();
        assert_eq!(entry.mode, ExternalShellMode::Live);
        let expected = match name {
            "livebun" if upgraded && cfg!(windows) => Some("live-bun-v3"),
            "livebun" => Some("live-bun-v2"),
            _ if upgraded => Some("runtime-bound-v1"),
            "livenative" if cfg!(windows) => Some("native-cmd-v2"),
            _ => None,
        };
        assert_eq!(entry.launcher_format.as_deref(), expected, "{name}");
        if upgraded || name == "livebun" {
            assert_eq!(
                entry.launcher_config_dir.as_ref(),
                Some(&case.0.join("runtime"))
            );
        }
    }
}

fn launch_live(case: &Case, name: &str, project: bool, conflict: bool, expected: &str) {
    let launcher = case.0.join("runtime/bin").join(name);
    #[cfg(unix)]
    let mut cmd = case.command(&launcher, project);
    #[cfg(windows)]
    let mut cmd = {
        let ps = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut cmd = case.command(&ps, project);
        cmd.args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(launcher.with_extension("ps1"));
        cmd
    };
    let cli = if conflict { "current-bin" } else { "old-bin" };
    cmd.env(
        "PATH",
        std::env::join_paths([case.0.join(cli), case.0.join("tools")]).unwrap(),
    );
    if conflict {
        cmd.env("SHINE_CONFIG_DIR", case.0.join("other"));
    }
    let (out, err) = case.run(cmd.env("DO_NOT_TRACK", "1").arg("two words"), 0);
    assert_eq!(out.trim(), format!("{expected} two words"), "{name}: {err}");
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142 and Bun on PATH"]
fn h10_live_upgrade_binds_rendering_but_keeps_project_inputs() {
    let (case, old) = Case::installation();
    // Windows PowerShell 5.1 reads 2.14.2's BOM-less scripts using the
    // system code page. A misdecoded --config-dir could leave this fixture.
    #[cfg(windows)]
    assert!(
        case.0.to_str().is_some_and(str::is_ascii),
        "choose an ASCII temp directory for 2.14.2 Shell launchers"
    );
    live_sources(&case);
    let grant_live = |binary: &Path| {
        for name in LIVE {
            case.invoke(
                binary,
                &[
                    "trust",
                    "grant",
                    &format!("shell/demo/{name}"),
                    "--development",
                    "--yes",
                ],
                0,
            );
        }
    };
    grant_live(old);
    case.invoke(old, &["install", "shell/demo", "--yes"], 0);
    verify_live(&case, false);
    for (dir, binary) in [("old-bin", old), ("current-bin", Path::new(CURRENT))] {
        fs::create_dir(case.0.join(dir)).unwrap();
        fs::copy(
            binary,
            case.0
                .join(dir)
                .join(format!("shine{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let evidence = || {
        (
            case.bytes(SHELL),
            case.bytes(TRUST),
            LIVE.map(|name| case.launchers(name)),
        )
    };
    let old_files = evidence();
    let launch = |project, conflict, expected: [&str; 3]| {
        for (name, value) in LIVE.into_iter().zip(expected) {
            launch_live(&case, name, project, conflict, value);
        }
    };
    let user = ["plain user", "shared user", "shared"];
    launch(false, false, user);
    case.current(&["shell", "list"], 0);
    let stale = case.current(&["upgrade", "shell/demo", "--yes"], 1);
    assert!(
        stale.contains("shell_live_requires_development_trust"),
        "{stale}"
    );
    assert!(evidence() == old_files);
    grant_live(Path::new(CURRENT));
    let reviewed = evidence();
    assert!(reviewed.0 == old_files.0 && reviewed.2 == old_files.2);
    let denied = case.current(&["upgrade", "shell/demo"], 1);
    assert!(denied.contains("approval requires"), "{denied}");
    assert!(evidence() == reviewed);
    case.current(&["upgrade", "shell/demo", "--yes"], 0);
    verify_live(&case, true);
    let upgraded = evidence();
    assert!(upgraded.1 == reviewed.1);
    assert!(upgraded.2[0] != old_files.2[0] && upgraded.2[2] != old_files.2[2]);
    launch(false, true, user);
    case.write("runtime/shine.env.toml", "VALUE='updated'\n");
    launch(true, true, ["plain project", "updated project", "updated"]);
    assert!(evidence() == upgraded);
    let native = if cfg!(windows) {
        "native.ps1"
    } else {
        "native.sh"
    };
    let renders = || {
        ["livebun.ts", native].map(|source| {
            fs::read_to_string(case.0.join("runtime/rendered/shell/demo").join(source)).unwrap()
        })
    };
    let published = renders();
    for text in &published {
        assert!(text.contains("updated") && !text.contains("project-render"));
    }
    case.write("runtime/shine.env.toml", "VALUE='old-reader'\n");
    let refused = case.invoke(old, &["__shell-render", "shell/demo/livenative"], 1);
    assert!(
        refused.contains("shell manifest schema version 3 is newer"),
        "{refused}"
    );
    assert_eq!(renders(), published);
    assert!(evidence() == upgraded);
}
