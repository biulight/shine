//! Process-level routing and consent contracts, independent of module layout.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

#[path = "support/output.rs"]
mod output;
#[path = "support/state_upgrade.rs"]
mod state_upgrade;
#[cfg(windows)]
#[path = "support/windows_tools.rs"]
mod windows_tools;

use output::{assert_failed_with, assert_stderr_contains};

#[track_caller]
fn assert_stdout_contains(output: &Output, needle: &str) {
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(needle),
        "expected stdout to contain {needle:?}\n{output:?}"
    );
}

fn combined_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

// A prerelease build cannot use its own version in the stable update cache.
const CACHED_STABLE_VERSION: &str = "2.14.2";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("shine-dispatch-{}", uuid::Uuid::new_v4()));
        for path in ["home", "home/AppData/Roaming", "home/AppData/Local", "tmp"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        Self(root)
    }
    fn with_empty_state() -> (Self, PathBuf) {
        let fixture = Self::new();
        let state = fixture.0.join("state");
        fs::create_dir(&state).unwrap();
        (fixture, state)
    }
    fn with_cached_version() -> Self {
        let fixture = Self::new();
        fixture.cache_stable_version("state");
        fixture
    }
    fn for_migration() -> Self {
        let f = Self::new();
        f.init_migration_files();
        f
    }
    fn init_migration_files(&self) {
        // Keep both discovery walks local even when the test supplies only one file.
        fs::write(self.0.join("shine.config.toml"), "").unwrap();
        fs::write(self.0.join("shine.workspace.toml"), "version=2\n").unwrap();
    }
    fn command(&self) -> Command {
        self.configure(Command::new(env!("CARGO_BIN_EXE_shine")))
    }
    fn implicit_home(&self) -> Command {
        let mut command = self.command();
        command
            .env_remove("SUDO_USER")
            .env_remove("SHINE_CONFIG_DIR");
        command
    }
    fn cache_stable_version(&self, registry: &str) {
        let state = self.0.join(registry);
        fs::create_dir_all(&state).unwrap();
        let cache = serde_json::json!({
            "latest_version": CACHED_STABLE_VERSION,
            "checked_at_unix_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
        });
        fs::write(state.join("update-check.json"), cache.to_string()).unwrap();
    }
    fn run_with_presets(&self, presets: &std::path::Path, args: &[&str]) -> Output {
        self.command()
            .env("SHINE_PRESETS", presets)
            .args(args)
            .output()
            .unwrap()
    }

    #[track_caller]
    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    #[track_caller]
    fn run_in(&self, cwd: &std::path::Path, args: &[&str]) -> Output {
        self.command().current_dir(cwd).args(args).output().unwrap()
    }

    fn run_no_color(&self, args: &[&str]) -> Output {
        self.command()
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap()
    }

    fn run_without_sudo_user(&self, args: &[&str]) -> Output {
        self.command()
            .env_remove("SUDO_USER")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap()
    }

    #[track_caller]
    fn run_expect_code(&self, args: &[&str], code: i32) -> Output {
        let output = self.run_no_color(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }

    fn configure(&self, mut command: Command) -> Command {
        #[cfg(windows)]
        windows_tools::isolate_path(&mut command);
        // Keep the real host's temporary operation lock shared only within this fixture.
        let temp = self.0.join("tmp");
        // macOS Sys profiles require Zsh even when the test runner uses Bash.
        #[cfg(target_os = "macos")]
        command.env("SHELL", "/bin/zsh");
        command
            .current_dir(&self.0)
            .env("TMP", &temp)
            .env("TEMP", &temp)
            .env("TMPDIR", &temp)
            .env("HOME", self.0.join("home"))
            .env("USERPROFILE", self.0.join("home"))
            .env("APPDATA", self.0.join("home/AppData/Roaming"))
            .env("LOCALAPPDATA", self.0.join("home/AppData/Local"))
            .env("SHINE_CONFIG_DIR", self.0.join("state"))
            .env_remove("SHINE_PRESETS")
            .stdin(Stdio::null());
        command
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn configure_color(command: &mut Command, no_color: bool, force_color: Option<&str>) {
    command.env("TERM", "xterm-256color");
    for key in [
        "NO_COLOR",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "CLICOLOR",
        "IGNORE_IS_TERMINAL",
    ] {
        command.env_remove(key);
    }
    if no_color {
        command.env("NO_COLOR", "1");
    }
    if let Some(key) = force_color {
        command.env(key, "1");
    }
}

// Include entries, link targets, file bytes and timestamps so creating a lock,
// cache or journal, or rewriting an equal receipt, fails a read-only regression.
type UpgradeTreeState = std::collections::BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime, u32)>;

fn upgrade_tree_state(root: &std::path::Path) -> UpgradeTreeState {
    fn visit(root: &std::path::Path, path: &std::path::Path, entries: &mut UpgradeTreeState) {
        let metadata = fs::symlink_metadata(path).unwrap();
        let bytes = if metadata.is_symlink() {
            fs::read_link(path)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else if metadata.is_file() {
            fs::read(path).unwrap()
        } else {
            Vec::new()
        };
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        };
        #[cfg(not(unix))]
        let mode = u32::from(metadata.permissions().readonly());
        entries.insert(
            path.strip_prefix(root).unwrap().to_path_buf(),
            (bytes, metadata.modified().unwrap(), mode),
        );
        if metadata.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                visit(root, &entry.unwrap().path(), entries);
            }
        }
    }
    let mut entries = std::collections::BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

#[test]
fn project_discovery_never_skips_a_broken_nearest_config() {
    let f = Fixture::with_cached_version();
    let cwd = f.0.join("nested/child");
    fs::create_dir_all(&cwd).unwrap();
    let nearest = f.0.join("nested/shine.config.toml");
    fs::write(
        f.0.join("shine.config.toml"),
        "presets_dir='source'\ngpg_key_id='legacy'\n[env]\nTOKEN='PARENT_CANARY'\n",
    )
    .unwrap();
    fs::create_dir_all(f.0.join("source/app/stage-parent")).unwrap();
    fs::create_dir_all(f.0.join("state/presets/app/stage-user")).unwrap();
    let words = ["app", "install", "sta"];
    let run = |args: &[&str]| f.run_in(&cwd, args);
    assert_eq!(run(&["env", "get", "TOKEN"]).stdout, b"PARENT_CANARY\n");
    assert!(complete_words_in(&f, &cwd, &words).contains(&"stage-user".to_owned()));

    let check = || {
        let before = upgrade_tree_state(&f.0);
        for args in [
            &["env", "get", "TOKEN"][..],
            &["env", "set", "TOKEN", "changed"],
            &["state", "migrate", "--dry-run"],
            &["state", "migrate"],
            &["init", "--yes"],
        ] {
            let output = run(args);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains("shine.config.toml"), "{args:?}: {error}");
            assert!(
                !error.contains("CANARY") && output.stdout.is_empty(),
                "{output:?}"
            );
        }
        let candidates = complete_words_in(&f, &cwd, &words);
        assert!(candidates == ["stage-user"], "{candidates:?}");
        assert_eq!(upgrade_tree_state(&f.0), before);
    };
    fs::create_dir(&nearest).unwrap();
    check();
    fs::remove_dir(&nearest).unwrap();
    fs::write(&nearest, "presets_dir=['INVALID_CANARY'").unwrap();
    check();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } != 0 {
            fs::write(&nearest, "[env]\nTOKEN='PRIVATE_CANARY'\n").unwrap();
            let permissions = fs::metadata(&nearest).unwrap().permissions();
            let before = upgrade_tree_state(&f.0);
            fs::set_permissions(&nearest, fs::Permissions::from_mode(0o000)).unwrap();
            let output = run(&["env", "get", "TOKEN"]);
            let candidates = complete_words_in(&f, &cwd, &words);
            fs::set_permissions(&nearest, permissions).unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(output.stdout.is_empty() && candidates == ["stage-user"]);
            assert!(!String::from_utf8_lossy(&output.stderr).contains("CANARY"));
            assert_eq!(upgrade_tree_state(&f.0), before);
        }
        fs::remove_file(&nearest).unwrap();
        std::os::unix::fs::symlink("missing", &nearest).unwrap();
        check();
    }
}

#[cfg(unix)]
#[test]
fn f16_read_only_env_accepts_search_only_runtime() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (f, state) = Fixture::with_empty_state();
    let config = state.join("config.toml");
    let original = "[env]\nSEARCH_ONLY='visible'\n";
    fs::write(&config, original).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o100)).unwrap();
    let listing = fs::read_dir(&state);
    let contents = fs::read_to_string(&config);
    let results = [
        &["env", "get", "SEARCH_ONLY"][..],
        &["env", "list"],
        &["env", "explain", "SEARCH_ONLY"],
    ]
    .map(|args| f.run_no_color(args));
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        listing.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(contents.unwrap(), original);
    for result in &results {
        assert!(result.status.success(), "{results:?}");
    }
    assert_eq!(results[0].stdout, b"visible\n");
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
}

#[test]
fn user_lifecycle_ignores_project_sources_and_values_but_execution_still_requires_them() {
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    fs::write(
        state.join("config.toml"),
        "schema_version=3\n[env]\nPROFILE='account'\n",
    )
    .unwrap();
    let source = state.join("presets/app/demo");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("shine.toml"), "metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nenvironment=[{name='PROFILE',sensitivity='plain'}]\n[[files]]\nsource='settings'\ntransforms=['template']\n").unwrap();
    fs::write(source.join("settings"), "@@PROFILE@@\n").unwrap();
    let marker = f.0.join("shine.config.toml");
    fs::write(&marker, "presets_dir='missing'\npresets_overlay_dir='missing-overlay'\napp_default_dest_root='elsewhere'\n[env]\nPROFILE='project'\n").unwrap();
    let installed = f.0.join("home/demo/settings");
    for args in [
        &["app", "info", "demo"][..],
        &["info", "app/demo"],
        &["install", "app/demo", "--dry-run"],
        &["install", "app/demo", "--yes"],
    ] {
        f.run_expect_code(args, 0);
    }
    assert_eq!(fs::read(&installed).unwrap(), b"account\n");
    fs::write(&marker, "[env]\nPROFILE='project'").unwrap();
    assert_eq!(
        f.run_expect_code(&["env", "get", "PROFILE"], 0).stdout,
        b"project\n"
    );
    fs::write(&marker, "bad=['PROJECT_CANARY'").unwrap();
    fs::write(state.join("shine.env.toml"), "PROFILE='updated'").unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(&installed).unwrap(), b"updated\n");
    // Even with matching bytes, a template plan still has an Env permission.
    // ADR 0153 requires ordinary review rather than the no-permissions fast path.
    let before = upgrade_tree_state(&f.0);
    f.run_expect_code(&["update", "app/demo"], 0);
    assert_eq!(upgrade_tree_state(&f.0), before);
    let review = f.run_expect_code(&["upgrade", "app/demo", "--full-plan", "--verbose"], 0);
    assert_stdout_contains(&review, "PROFILE");
    assert_eq!(upgrade_tree_state(&f.0), before);
    f.run_expect_code(&["app", "uninstall", "demo", "--yes"], 0);
    assert!(!installed.exists());
    assert_eq!(fs::read(&marker).unwrap(), b"bad=['PROJECT_CANARY'");
}

#[test]
fn registry_only_run_and_targeted_inspection_leave_missing_user_state_absent() {
    let f = Fixture::new();
    fs::write(f.0.join("shine.config.toml"), "broken=['PROJECT_CANARY'").unwrap();
    let before = upgrade_tree_state(&f.0);
    for args in [
        &["list"][..],
        &["list", "--available", "app"],
        &["shell", "list"],
        &["task", "list"],
        &["preset", "overlay", "info"],
    ] {
        f.run_expect_code(args, 0);
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
    for args in [
        &["update", "app/missing"][..],
        &["trust", "inspect", "app/missing"],
        &["app", "info", "missing"],
    ] {
        let output = f.run_expect_code(args, 1);
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("shine.config.toml"),
            "{output:?}"
        );
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
    let exe = env!("CARGO_BIN_EXE_shine");
    f.run_expect_code(&["env", "run", "--no-workspace", "--", exe, "--version"], 0);
    let failure = f.run_expect_code(
        &[
            "env",
            "run",
            "--no-workspace",
            "--with",
            "TOKEN",
            "--",
            exe,
            "--version",
        ],
        1,
    );
    assert!(
        failure.stdout.is_empty()
            && String::from_utf8_lossy(&failure.stderr).contains("shine.config.toml")
    );
    assert_eq!(upgrade_tree_state(&f.0), before);
}

#[test]
fn f16_reserved_outputs_stop_before_initialization_or_keygen() {
    let f = Fixture::new();
    for name in [
        "config-write.lock",
        "proxy-lifecycle.lock",
        "config.toml",
        "trust.lock/child",
    ] {
        let target = format!("state/{name}");
        for args in [
            &[
                "env", "secret", "identity", "init", "--output", &target, "--force",
            ][..],
            &["preset", "link", &target, "--create"],
            &["self", "install", "--dest", &target],
        ] {
            let out = f
                .command()
                .env("PATH", f.0.join("tmp"))
                .args(args)
                .output()
                .unwrap();
            assert!(
                !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("reserved"),
                "{args:?}: {out:?}"
            );
            assert!(!f.0.join("state").exists());
        }
    }
}

#[test]
fn f16_review_overlay_export_omits_configuration_locks_after_env_edit() {
    let f = Fixture::new();
    f.run_expect_code(&["preset", "overlay", "link", "./manual", "--create"], 0);
    f.run_expect_code(&["env", "set", "PROFILE", "updated", "--overlay"], 0);
    let manual = f.0.join("manual");
    let lock = ".shine.env.toml.shine.lock";
    assert!(!manual.join(lock).exists());
    // An old writer's persistent file is left alone even while held.
    let legacy = fs::OpenOptions::new()
        .read(true)
        .create(true)
        .append(true)
        .open(manual.join(lock))
        .unwrap();
    legacy.try_lock().unwrap();
    f.run_expect_code(&["env", "set", "PROFILE", "updated-again", "--overlay"], 0);
    let seal = "workspace/.shine-seal.lock";
    fs::create_dir(manual.join("workspace")).unwrap();
    let held = fs::File::create(manual.join(seal)).unwrap();
    held.try_lock().unwrap();
    fs::write(manual.join("bun.lock"), b"keep").unwrap();
    let export = f.0.join("exported");
    for args in [
        &["preset", "export", "exported"][..],
        &["preset", "export", "exported", "--force"],
    ] {
        f.run_expect_code(args, 0);
        assert!(manual.join(lock).is_file());
        assert!(!export.join(lock).exists());
        assert!(!export.join(seal).exists());
        let probe = fs::File::options()
            .write(true)
            .open(manual.join(seal))
            .unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        assert!(
            fs::read_to_string(export.join("shine.env.toml"))
                .unwrap()
                .contains("updated")
        );
        assert_eq!(fs::read(export.join("bun.lock")).unwrap(), b"keep");
    }
}

#[test]
fn f16_export_checks_the_entire_inventory_before_initialization() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("state")).unwrap();
    fs::create_dir_all(f.0.join("manual/state")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "presets_overlay_dir='../manual'",
    )
    .unwrap();
    fs::write(f.0.join("manual/state/config-write.lock"), "collision").unwrap();
    let before = upgrade_tree_state(&f.0);
    let out = f.run_expect_code(&["preset", "export", ".", "--force"], 1);
    assert_stderr_contains(&out, "reserved");
    assert_eq!(upgrade_tree_state(&f.0), before);
}

#[test]
fn exporting_to_a_parent_cannot_publish_into_the_reserved_overlay() {
    let f = Fixture::new();
    let state = f.0.join("state");
    fs::create_dir_all(state.join("overlay")).unwrap();
    fs::create_dir_all(f.0.join("manual/overlay")).unwrap();
    fs::write(state.join("config.toml"), "presets_overlay_dir='../manual'").unwrap();
    fs::write(state.join("overlay/marker"), "retained").unwrap();
    fs::write(f.0.join("manual/overlay/marker"), "replacement").unwrap();
    let before = upgrade_tree_state(&state);
    let output = f.run_no_color(&["preset", "export", "state", "--force"]);
    assert_eq!(fs::read(state.join("overlay/marker")).unwrap(), b"retained");
    assert!(
        !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("read-only")
    );
    assert_eq!(upgrade_tree_state(&state), before);
}

#[test]
fn export_cannot_occupy_a_future_mirror_with_a_file() {
    let (f, state) = Fixture::with_empty_state();
    fs::create_dir(f.0.join("manual")).unwrap();
    fs::write(state.join("config.toml"), "presets_overlay_dir='../manual'").unwrap();
    let name = if cfg!(any(windows, target_os = "macos")) {
        "OvErLaY"
    } else {
        "overlay"
    };
    fs::write(f.0.join("manual").join(name), "file").unwrap();
    let before = upgrade_tree_state(&state);
    let output = f.run_expect_code(&["preset", "export", "state"], 1);
    assert_stderr_contains(&output, "read-only");
    assert_eq!(upgrade_tree_state(&state), before);
}

#[test]
fn user_overlay_writes_recheck_only_the_user_source_and_protect_detached_mirrors() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let manual = f.0.join("manual");
    let mirror = state.join("overlay/subdir");
    fs::create_dir_all(&manual).unwrap();
    fs::create_dir_all(&mirror).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&mirror, f.0.join("alias")).unwrap();
    fs::write(f.0.join("shine.config.toml"), "bad=[").unwrap();
    fs::write(state.join("config.toml"), "presets_overlay_dir='../manual'").unwrap();
    let args = ["env", "set", "PROFILE", "updated", "--overlay"];
    let saved = f.run_expect_code(&args, 0);
    assert!(String::from_utf8_lossy(&saved.stderr).contains("file was saved"));
    assert!(
        fs::read_to_string(manual.join("shine.env.toml"))
            .unwrap()
            .contains("updated")
    );
    for dir in ["overlay/subdir", "overlay/subdir/../subdir"] {
        fs::write(
            state.join("config.toml"),
            format!("presets_overlay_dir='{dir}'"),
        )
        .unwrap();
        let before = upgrade_tree_state(&state);
        for args in [
            &args[..],
            &["preset", "link", "state/overlay/new", "--create"],
            &[
                "preset",
                "link",
                "state/overlay.shine-clone-tmp/new",
                "--create",
            ],
            &[
                "preset",
                "link",
                "state/.shine-overlay-clone-test/new",
                "--create",
            ],
            #[cfg(unix)]
            &["preset", "link", "alias/../missing/nested", "--create"],
            #[cfg(unix)]
            &["preset", "link", "alias/../missing/../../safe", "--create"],
            &["preset", "overlay", "link", "state/overlay/subdir"],
            &["preset", "export", "state/overlay/new"],
        ] {
            let output = f.run_expect_code(args, 1);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("read-only"),
                "{args:?}: {output:?}"
            );
            assert_eq!(upgrade_tree_state(&state), before);
        }
    }
}

#[test]
fn concurrent_first_shell_lists_leave_the_runtime_untouched() {
    use std::sync::Barrier;

    let fixture = Fixture::with_cached_version();

    let before = upgrade_tree_state(&fixture.0);
    let start = Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let mut command = fixture.command();
                command
                    .env("TOKIO_WORKER_THREADS", "2")
                    .args(["shell", "list"]);
                start.wait();
                let output = command.output().unwrap();
                assert!(output.status.success(), "{output:?}");
            });
        }
    });
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[test]
fn user_commands_ignore_broken_project_inputs_without_initializing_on_reads() {
    let f = sys_output_fixture();
    let marker = f.0.join("shine.config.toml");
    fs::write(f.0.join("shine.env.toml"), "VALUE = [ 'SIDECAR_CANARY'").unwrap();
    for contents in [
        None,
        Some("presets_dir = ['CONFIG_CANARY'"),
        Some("presets_dir='missing'\n[env]\nVALUE='local'\n"),
    ] {
        if let Some(text) = contents {
            fs::write(&marker, text).unwrap();
        } else {
            fs::create_dir(&marker).unwrap();
        }
        let before = upgrade_tree_state(&f.0);
        for args in [
            &["list"][..],
            &["list", "--available"],
            &["shell", "list"],
            &["app", "list"],
            &["sys", "list"],
            &["sys", "list"],
            &["task", "list"],
            &["preset", "overlay", "info"],
            &["env", "secret", "identity", "list"],
            &["upgrade", "--yes"],
        ] {
            let output = f.run_expect_code(args, 0);
            assert!(!String::from_utf8_lossy(&output.stderr).contains("CANARY"));
            assert_eq!(upgrade_tree_state(&f.0), before, "{args:?}");
        }
        let failure = f.run_expect_code(&["env", "get", "VALUE"], 1);
        assert!(!String::from_utf8_lossy(&failure.stderr).contains("CANARY"));
        assert!(failure.stdout.is_empty());
        if contents.is_none() {
            fs::remove_dir(&marker).unwrap();
        }
    }
}

fn remove_lifecycle_locks(state: &std::path::Path) {
    for domain in ["app", "shell", "sys"] {
        let lock = state.join(format!("{domain}-lifecycle.lock"));
        if lock.exists() {
            fs::remove_file(lock).unwrap();
        }
    }
}

#[track_caller]
fn assert_occurrences(text: &str, needle: &str, expected: usize) {
    let count = text.matches(needle).count();
    assert_eq!(count, expected, "{needle:?} in {text}");
}

#[test]
fn converged_upgrade_does_not_initialize_an_empty_configuration() {
    let fixture = Fixture::new();
    let before = upgrade_tree_state(&fixture.0);
    for args in [
        vec!["upgrade"],
        vec!["upgrade", "--yes"],
        vec!["upgrade", "--verbose", "--full-plan"],
    ] {
        let output = fixture.run_no_color(&args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_stdout_contains(&output, "Nothing to upgrade.");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(upgrade_tree_state(&fixture.0), before, "{args:?}");
    }
}

#[test]
fn converged_upgrade_warns_once_for_an_old_schema_without_migrating() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("state")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=2\nallow_sys_code=true\n",
    )
    .unwrap();
    let before = upgrade_tree_state(&f.0);
    let out = f.run_expect_code(&["upgrade"], 0);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Nothing to upgrade."));
    for warning in [
        "Runtime config schema is behind: 2 -> 3",
        "allow_app_hooks/allow_sys_code are retired",
    ] {
        assert_occurrences(&err, warning, 1);
    }
    assert!(err.contains("shine state migrate --dry-run"), "{err}");
    assert_eq!(upgrade_tree_state(&f.0), before);
}

#[test]
fn missing_upgrade_targets_never_suggest_skipping_admin_based_on_their_names() {
    let f = Fixture::with_cached_version();
    fs::create_dir_all(f.0.join("state/presets")).unwrap();
    for (target, expected) in [
        ("app/sudo-test", "preset category not found"),
        ("shell/sudo", "preset category not found"),
        ("app/administrator", "preset category not found"),
        ("sys/sudo", "unknown sys item"),
    ] {
        let out = f.run_expect_code(&["upgrade", target], 1);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(expected)
                && err.contains(target.split_once('/').unwrap().1)
                && !err.contains("--skip-admin"),
            "{target}: {err}"
        );
    }
}

#[test]
fn converged_upgrade_is_read_only_for_all_domains_and_output_modes() {
    let fixture = sys_output_fixture();
    fs::write(fixture.0.join("shine.config.toml"), "broken = [").unwrap();
    let state = fixture.0.join("state");
    let app = state.join("presets/app/demo");
    let shell = state.join("presets/shell/demo");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&shell).unwrap();
    fs::write(
        app.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/.config/demo'\n[[files]]\nsource='config.txt'\n",
    )
    .unwrap();
    fs::write(app.join("config.txt"), "static data\n").unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    fs::write(
        shell.join("shine.toml"),
        format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\n"),
    )
    .unwrap();
    fs::write(shell.join(script), "# Never executed\n").unwrap();
    for args in [
        vec!["app", "install", "demo", "--yes"],
        vec!["trust", "grant", "shell/demo/tool", "--yes"],
        vec!["shell", "install", "demo", "--yes"],
    ] {
        let output = fixture.run_no_color(&args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    // No-op planning must not depend on the advisory version gate or recreate
    // any lifecycle lock that only an executing operation needs.
    remove_lifecycle_locks(&state);
    let mut next_patch = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    next_patch.patch += 1;
    next_patch.pre = semver::Prerelease::EMPTY;
    fs::write(state.join("update-check.json"),serde_json::to_vec(&serde_json::json!({"latest_version":next_patch.to_string(),"checked_at_unix_secs":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()})).unwrap()).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    for target in [Some("app/demo/config.txt"), Some("shell/demo/tool"), None] {
        for options in [
            vec![],
            vec!["--yes"],
            vec!["--verbose"],
            vec!["--verbose", "--full-plan"],
        ] {
            let mut args = vec!["upgrade"];
            if let Some(target) = target {
                args.push(target);
            }
            args.extend(options);
            let output = fixture.run_no_color(&args);
            assert!(output.status.success(), "{args:?}: {output:?}");
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("Nothing to upgrade."), "{args:?}: {output:?}");
            assert!(
                !text.contains("filesystem write")
                    && !text.contains("filesystem remove")
                    && !text.contains("Code boundaries"),
                "{text}"
            );
            assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
            assert_eq!(upgrade_tree_state(&fixture.0), before, "{args:?}");
        }
    }
    fs::remove_file(state.join("config.toml")).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    let output = fixture.run_no_color(&["upgrade", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    assert_stdout_contains(&output, "Nothing to upgrade.");
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[test]
fn rendered_shell_upgrade_groups_template_changes_and_keeps_verbose_diagnostics() {
    let fixture = sys_output_fixture();
    let preset = fixture.0.join("state/presets/shell/proxy");
    fs::create_dir_all(&preset).unwrap();
    let script = if cfg!(windows) {
        "setproxy.ps1"
    } else {
        "setproxy.sh"
    };
    fs::write(
        preset.join("shine.toml"),
        format!(
            "metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='setproxy'\n\
                 transforms=['template']\n[files.permissions]\nschema_version=1\n\
                 environment=[{{name='PROXY_LABEL',sensitivity='plain'}}]\n"
        ),
    )
    .unwrap();
    fs::write(preset.join(script), "# @@PROXY_LABEL@@\n").unwrap();
    let run = |args: &[&str], label: &str| {
        fs::write(
            fixture.0.join("state/config.toml"),
            format!("schema_version=3\n[env]\nPROXY_LABEL='{label}'\n"),
        )
        .unwrap();
        let output = fixture
            .command()
            .env("NO_COLOR", "1")
            .env("SHINE_PRESETS", fixture.0.join("state/presets"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["trust", "grant", "shell/proxy/setproxy", "--yes"], "old");
    run(&["shell", "install", "proxy", "--yes"], "old");
    let compact = run(&["upgrade", "shell/proxy", "--yes"], "new");
    assert!(compact.starts_with("Upgrade shell/proxy\n"), "{compact}");
    assert!(
        compact.contains("Update rendered output for setproxy"),
        "{compact}"
    );
    assert!(!compact.contains("shell_rendered_replace_transaction"));
    let rendered = fixture.0.join("state/rendered/shell/proxy").join(script);
    assert_eq!(fs::read_to_string(rendered).unwrap(), "# new\n");
    for (args, label) in [
        (&["upgrade", "--verbose", "--yes"][..], "verbose"),
        (&["upgrade", "--verbose", "--full-plan", "--yes"], "full"),
    ] {
        let detailed = run(args, label);
        assert!(
            detailed.contains("shell_rendered_replace_transaction"),
            "{detailed}"
        );
    }
}

#[test]
fn snapshot_only_upgrade_still_requires_approval_and_preserves_trust() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/shell/demo");
    fs::create_dir_all(&preset).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    let metadata = format!(
        "metadata_schema_version=2\ndescription='old'\n[[files]]\nsource='{script}'\ntarget='tool'\n"
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(preset.join(script), "# Never executed\n").unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    fixture.cache_stable_version("state");
    for args in [
        vec!["trust", "grant", "shell/demo/tool", "--yes"],
        vec!["shell", "install", "demo", "--yes"],
    ] {
        let output = fixture.run_no_color(&args);
        assert!(output.status.success(), "{output:?}");
    }
    let trust = fs::read(state.join("trust.toml")).unwrap();
    let receipt = fs::read(state.join("shell-manifest.toml")).unwrap();
    fs::write(
        preset.join("shine.toml"),
        metadata.replace("'old'", "'new'"),
    )
    .unwrap();
    // The reviewed version includes metadata even if the script bytes match.
    for args in [&["upgrade", "demo"][..], &["upgrade", "demo", "--yes"]] {
        let denied = fixture.run_expect_code(args, 1);
        assert_stdout_contains(&denied, "shell_external_code_not_allowed");
    }
    assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
    fixture.run_expect_code(&["trust", "grant", "shell/demo/tool", "--yes"], 0);
    let trust = fs::read(state.join("trust.toml")).unwrap();
    let denied = fixture.run_expect_code(&["upgrade", "demo"], 1);
    assert_stderr_contains(&denied, "approval requires");
    assert_eq!(
        fs::read(state.join("installed/shell/demo/shine.toml")).unwrap(),
        metadata.as_bytes()
    );
    assert_eq!(
        fs::read(state.join("shell-manifest.toml")).unwrap(),
        receipt
    );
    let applied = fixture.run_no_color(&["upgrade", "demo", "--yes"]);
    assert!(applied.status.success(), "{applied:?}");
    assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
    let before = upgrade_tree_state(&fixture.0);
    let noop = fixture.run_no_color(&["upgrade", "demo", "--verbose", "--full-plan"]);
    assert!(noop.status.success(), "{noop:?}");
    assert!(String::from_utf8_lossy(&noop.stdout).contains("Nothing to upgrade."));
    assert_eq!(upgrade_tree_state(&fixture.0), before);
    // Current delivery does not require re-enrolling trust merely to finish read-only.
    let trust_permissions = fs::metadata(state.join("trust.toml"))
        .unwrap()
        .permissions();
    fs::remove_file(state.join("trust.toml")).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    let noop = fixture.run_no_color(&["upgrade", "demo"]);
    assert!(noop.status.success(), "{noop:?}");
    assert!(String::from_utf8_lossy(&noop.stdout).contains("Nothing to upgrade."));
    assert_eq!(upgrade_tree_state(&fixture.0), before);
    fs::write(state.join("trust.toml"), &trust).unwrap();
    fs::set_permissions(state.join("trust.toml"), trust_permissions).unwrap();
    // Profile-only drift is still work even when the category and launcher are current.
    let profile = ["profile.sh", "profile.ps1", "config.fish"]
        .map(|name| state.join("shell").join(name))
        .into_iter()
        .find(|path| path.is_file())
        .unwrap();
    let current_profile = fs::read(&profile).unwrap();
    fs::write(&profile, "outdated profile\n").unwrap();
    let receipt = fs::read(state.join("shell-manifest.toml")).unwrap();
    let denied = fixture.run_expect_code(&["upgrade", "demo"], 1);
    assert_stderr_contains(&denied, "approval requires");
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("Nothing to upgrade."));
    assert_eq!(fs::read(&profile).unwrap(), b"outdated profile\n");
    assert_eq!(
        fs::read(state.join("shell-manifest.toml")).unwrap(),
        receipt
    );
    let repaired = fixture.run_no_color(&["upgrade", "demo", "--yes"]);
    assert!(repaired.status.success(), "{repaired:?}");
    assert_eq!(fs::read(&profile).unwrap(), current_profile);
    assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
    // Changed code still needs a matching grant with --yes; snapshot-only
    // convergence cannot be used to bypass the external-code boundary.
    fs::write(preset.join(script), "# Changed code\n").unwrap();
    let blocked = fixture.run_expect_code(&["upgrade", "demo", "--yes"], 1);
    assert_stdout_contains(&blocked, "shell_external_code_not_allowed");
    assert!(!String::from_utf8_lossy(&blocked.stdout).contains("Nothing to upgrade."));
    assert_eq!(
        fs::read(state.join("installed/shell/demo").join(script)).unwrap(),
        b"# Never executed\n"
    );
    assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
}

#[cfg(unix)]
fn test_pty() -> (fs::File, fs::File) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty initializes both descriptors; defaults are sufficient.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    for fd in [master, slave] {
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );
    }
    // SAFETY: each descriptor returned by openpty is owned exactly once.
    let master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    (master, slave)
}

// Drain concurrently: a complete review can fill the PTY before the child exits.
#[cfg(unix)]
fn output_with_terminal(
    mut command: Command,
    terminal_stdout: bool,
) -> (std::process::Output, Vec<u8>) {
    use std::io::Read;
    use std::os::fd::AsRawFd;

    let (mut master, slave) = test_pty();
    // Keep unread macOS PTY data alive until after the child exits.
    let keep_alive = slave.try_clone().unwrap();
    if terminal_stdout {
        command.stdout(Stdio::from(slave));
    } else {
        command.stderr(Stdio::from(slave));
    }
    assert_eq!(
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) },
        0
    );
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_finished = finished.clone();
    let reader = std::thread::spawn(move || {
        let mut terminal = Vec::new();
        loop {
            match master.read_to_end(&mut terminal) {
                Ok(_) => break,
                Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if reader_finished.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => panic!("reading test PTY: {error}"),
            }
        }
        terminal
    });
    let output = command.output().unwrap();
    drop(command);
    finished.store(true, std::sync::atomic::Ordering::Release);
    let terminal = reader.join().unwrap();
    drop(keep_alive);
    (output, terminal)
}

fn display_path_fixture() -> Fixture {
    let mut fixture = Fixture::new();
    let root = fixture.0.with_extension(if cfg!(unix) {
        "display\nFORGED=path\r\t\u{1b}\\literal中文"
    } else {
        "display中文"
    });
    fs::rename(&fixture.0, &root).unwrap();
    fixture.0 = root;
    fixture
}

#[test]
fn stage2_catalog_redaction_and_description_use_the_user_base_inside_projects() {
    let f = Fixture::new();
    let base = f.0.join("state/presets");
    fs::create_dir_all(&base).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=3\n[env]\nCUSTOM_ID='USER_CANARY'\n",
    )
    .unwrap();
    fs::write(
        base.join("env.toml"),
        "[[variables]]\nkey='CUSTOM_ID'\nsensitive=true\ndescription='user metadata'\n",
    )
    .unwrap();
    fs::write(
        f.0.join("env.toml"),
        "[[variables]]\nkey='CUSTOM_ID'\nsensitive=false\ndescription='replacement'\n[[variables]]\nkey='OFFICE_ID'\nsensitive=true\ndescription='legacy'\n",
    ).unwrap();
    for project in [
        "",
        "presets_dir='.'\n[env]\nOFFICE_ID='OFFICE_CANARY'\n",
        "[env]\nCUSTOM_ID='PROJECT_CANARY'\n",
    ] {
        fs::write(f.0.join("shine.config.toml"), project).unwrap();
        let listed = f.run_expect_code(&["env", "list"], 0);
        let text = String::from_utf8(listed.stdout).unwrap();
        assert!(
            text.contains("<redacted>") && !text.contains("CANARY"),
            "{text}"
        );
        assert!(!text.contains("replacement"));
        let reveal = f.run_expect_code(&["env", "list", "--reveal"], 0);
        let revealed = String::from_utf8(reveal.stdout).unwrap();
        assert!(revealed.contains(if project.starts_with("[env]") {
            "PROJECT_CANARY"
        } else {
            "USER_CANARY"
        }));
        if project.starts_with("presets_dir") {
            assert!(revealed.contains("OFFICE_CANARY"));
        }
        let explain = f.run_expect_code(&["env", "explain", "CUSTOM_ID"], 0);
        let text = String::from_utf8(explain.stdout).unwrap();
        assert!(
            text.contains("Description source: preset catalog"),
            "{text}"
        );
        assert!(text.contains(if project.starts_with("[env]") {
            "Value source: project config"
        } else {
            "Value source: global config"
        }));
    }
}

#[test]
fn stage2_uninstall_preserves_historical_user_sources_without_receipts() {
    let f = Fixture::new();
    f.cache_stable_version("home/.shine");
    let root = f.0.join("home/.shine/presets");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("shine.config.toml"), "presets_dir='.'\n").unwrap();
    for area in ["app", "shell"] {
        let dir = root.join(area).join("private");
        fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.txt");
        fs::write(&notes, "source").unwrap();
        for arg in ["--dry-run", "--yes"] {
            let out = f
                .implicit_home()
                .current_dir(&root)
                .args([area, "uninstall", arg])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert_eq!(fs::read_to_string(&notes).unwrap(), "source");
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(
                !text.contains("app_preset_cache_purge")
                    && !text.contains("shell_cache_remove_transaction"),
                "{text}"
            );
        }
    }
}

#[test]
fn stage2_broker_checks_legacy_identity_without_direct_mappings() {
    let f = Fixture::with_cached_version();
    fs::write(f.0.join("state/shine.env.toml"), "BROKEN_CANARY=[").unwrap();
    let user = toml::Value::try_from(f.0.join("identity-not-created")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        format!("schema_version=3\nage_identity={user}\n"),
    )
    .unwrap();
    for identity in ["age_identities=[]", "age_identity='legacy.txt'"] {
        fs::write(f.0.join("shine.config.toml"), identity).unwrap();
        for trusted in [true, false] {
            let mut cmd = f.command();
            cmd.env("PATH", f.0.join("tmp"))
                .args(["ssh", "--secret-broker"]);
            if trusted {
                cmd.arg("--trust-remote-session");
            }
            let out = cmd.arg("fixture.invalid").output().unwrap();
            assert_failed_with(&out, "legacy project identity");
            assert!(!f.0.join("state/run/ssh").exists());
        }
    }
}

#[test]
fn env_list_checks_the_selected_catalog_before_printing_values() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let overlay = fixture.0.join("overlay");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&overlay).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\npresets_overlay_dir='../overlay'\n[env]\nCUSTOM_IDENTIFIER='fixture-value'\n").unwrap();
    let project = fixture.0.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("shine.config.toml"), "").unwrap();
    let catalog = overlay.join("env.toml");
    let run = |cwd: &std::path::Path| fixture.run_in(cwd, &["env", "list"]);
    for cwd in [&project, &fixture.0] {
        fs::write(
            &catalog,
            "[[variables]]\nkey='CUSTOM_IDENTIFIER'\ndescription='test'\nsensitive=true\n",
        )
        .unwrap();
        let listed = run(cwd);
        assert!(listed.status.success(), "{listed:?}");
        let output = String::from_utf8(listed.stdout).unwrap();
        assert!(output.contains("<redacted>") && !output.contains("fixture-value"));
        let assert_closed = |output: Output| {
            assert!(
                !output.status.success() && output.stdout.is_empty(),
                "{output:?}"
            );
            assert!(!String::from_utf8_lossy(&output.stderr).contains("fixture-value"));
        };
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&catalog, fs::Permissions::from_mode(0o000)).unwrap();
            let denied = run(cwd);
            fs::set_permissions(&catalog, fs::Permissions::from_mode(0o600)).unwrap();
            assert_closed(denied);
        }
        #[cfg(unix)]
        {
            let linked = fixture.0.join("linked-catalog");
            fs::rename(&catalog, &linked).unwrap();
            std::os::unix::fs::symlink(&linked, &catalog).unwrap();
            let output = run(cwd);
            // A project without a source inherits the custom runtime's external base.
            assert!(output.status.success(), "{output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.contains("<redacted>") && !stdout.contains("fixture-value"));
            // Embedded still rejects linked overlay catalogs, even inside a project.
            let home = fixture.0.join("home/.shine");
            fs::create_dir_all(&home).unwrap();
            fs::write(
                home.join("config.toml"),
                "schema_version=3
presets_overlay_dir='../../overlay'
[env]
CUSTOM_IDENTIFIER='fixture-value'
",
            )
            .unwrap();
            assert_closed(
                fixture
                    .implicit_home()
                    .current_dir(cwd)
                    .args(["env", "list"])
                    .output()
                    .unwrap(),
            );
            fs::remove_file(&linked).unwrap();
            assert_closed(run(cwd));
            fs::remove_file(&catalog).unwrap();
        }
        fs::write(&catalog, "invalid = 'fixture-value").unwrap();
        assert_closed(run(cwd));
        fs::remove_file(&catalog).unwrap();
        fs::create_dir(&catalog).unwrap();
        assert_closed(run(cwd));
        fs::remove_dir(&catalog).unwrap();
        assert!(run(cwd).status.success());
        fs::remove_dir(&overlay).unwrap();
        assert_closed(run(cwd));
        fs::create_dir(&overlay).unwrap();
    }
}

#[test]
fn env_list_requires_only_the_user_selected_explicit_base_at_the_state_default_path() {
    let fixture = Fixture::new();
    let project = fixture.0.join("project");
    fs::create_dir(&project).unwrap();
    let presets = fixture.0.join("state/presets");
    fs::write(
        project.join("shine.config.toml"),
        format!("presets_dir = {:?}\n", presets.to_str().unwrap()),
    )
    .unwrap();
    let list = || fixture.run_in(&project, &["env", "list"]);
    assert!(list().status.success());
    assert!(fixture.run_no_color(&["env", "list"]).status.success());
    assert!(!presets.exists());
    fs::create_dir_all(fixture.0.join("state")).unwrap();
    fs::write(
        fixture.0.join("state/config.toml"),
        "presets_dir='presets'\n",
    )
    .unwrap();
    let missing = list();
    assert!(!missing.status.success() && missing.stdout.is_empty());
    assert!(!presets.exists());
    fs::create_dir_all(&presets).unwrap();
    assert!(list().status.success());
}

#[cfg(unix)]
#[test]
fn migration_and_authoring_reject_colliding_native_preset_paths() {
    let fixture = Fixture::new();
    let root = fixture.0.join("source");
    let category = root.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    let nested = category.join("shine.toml");
    let literal = root.join(r"app/demo\shine.toml");
    let legacy = "dest='~/demo'\n[[files]]\nsource='config.txt'\n";
    fs::write(&nested, legacy).unwrap();
    fs::write(category.join("config.txt"), "data").unwrap();
    fs::write(&literal, format!("metadata_schema_version=2\n{legacy}")).unwrap();
    let migrate = fixture
        .command()
        .args(["preset", "migrate"])
        .arg(&root)
        .args(["--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(!migrate.status.success());
    let diagnostic = String::from_utf8(migrate.stderr).unwrap();
    let validate = fixture
        .command()
        .args(["preset", "validate"])
        .arg(&root)
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert!(!validate.status.success());
    let report: serde_json::Value = serde_json::from_slice(&validate.stdout).unwrap();
    let validation = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "invalid_preset_path")
        .unwrap()["message"]
        .as_str()
        .unwrap();
    for message in [&*diagnostic, validation] {
        assert!(message.contains("same logical path"), "{message}");
        assert!(
            message.contains(r"demo\\shine.toml") && message.contains("demo/shine.toml"),
            "{message}"
        );
    }
    assert_eq!(fs::read_to_string(nested).unwrap(), legacy);
}

#[test]
fn missing_selected_overlay_blocks_catalog_and_install_but_allows_receipt_cleanup() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let demo = state.join("presets/app/demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(
        demo.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/.demo'\n[[files]]\nsource='data'",
    )
    .unwrap();
    fs::write(demo.join("data"), "demo").unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='../missing-overlay'",
    )
    .unwrap();
    for args in [
        &["app", "list"][..],
        &["app", "install", "demo", "--dry-run"],
        &["app", "install", "demo", "--yes"],
        &["upgrade", "--yes"],
    ] {
        let result = f.run_no_color(args);
        assert!(!result.status.success(), "{args:?} {result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("missing-overlay"),
            "{args:?} {result:?}"
        );
    }
    assert!(!f.0.join("home/.demo/data").exists());
    let result = f.run_no_color(&["app", "uninstall", "demo", "--dry-run"]);
    assert!(result.status.success(), "{result:?}");
}

#[cfg(unix)]
#[test]
fn explicit_migration_captures_only_the_selected_category_through_apply() {
    let f = Fixture::new();
    let repo = f.0.join("repo");
    let app = repo.join("app/demo");
    let sibling = repo.join("app/sibling");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    // Two valid Unix filenames share a portable key. Only a repository-wide capture sees them.
    fs::write(sibling.join(r"a\b"), "one").unwrap();
    fs::create_dir(sibling.join("a")).unwrap();
    fs::write(sibling.join("a/b"), "two").unwrap();
    fs::write(
        app.join("shine.toml"),
        "dest='~/.demo'\n[[files]]\nsource='data'",
    )
    .unwrap();
    fs::write(app.join("data"), "demo").unwrap();
    for (path, mode) in [
        ("repo/app/demo", "--dry-run"),
        ("repo/app/demo/shine.toml", "--yes"),
    ] {
        let result = f.run_no_color(&["preset", "migrate", path, mode, "--format", "json"]);
        assert!(result.status.success(), "{result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["files"][0]["target"], "app/demo/shine.toml");
    }
    assert!(
        fs::read_to_string(app.join("shine.toml"))
            .unwrap()
            .contains("metadata_schema_version = 2")
    );
    let full = f.run_no_color(&["preset", "migrate", "repo", "--dry-run"]);
    assert!(!full.status.success(), "{full:?}");
    assert!(String::from_utf8_lossy(&full.stderr).contains("sibling"));
}

#[test]
fn authoring_entry_points_share_category_exclusions() {
    let f = Fixture::new();
    for name in ["node_modules", ".Git"] {
        let category = format!("presets/app/{name}");
        let path = f.0.join(&category);
        fs::create_dir_all(&path).unwrap();
        let original = "dest='~/.demo'\n[[files]]\nsource='data'\n";
        fs::write(path.join("shine.toml"), original).unwrap();
        fs::write(path.join("data"), "demo").unwrap();
        for target in [&category, &format!("{category}/shine.toml")] {
            for args in [
                vec!["preset", "migrate", target, "--yes"],
                vec!["preset", "validate", target],
                vec!["preset", "pack", target, "--output", "output.tar.gz"],
            ] {
                let result = f.run_no_color(&args);
                assert!(!result.status.success(), "{args:?}: {result:?}");
            }
            assert!(!f.0.join("output.tar.gz").exists());
        }
        assert_eq!(
            fs::read_to_string(path.join("shine.toml")).unwrap(),
            original
        );
    }
    let valid = f.0.join("presets/app/ordinary");
    fs::create_dir_all(&valid).unwrap();
    fs::write(
        valid.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/.demo'\n[[files]]\nsource='data'",
    )
    .unwrap();
    fs::write(valid.join("data"), "demo").unwrap();
    let repo = f.run_no_color(&["preset", "validate", "presets", "--format", "json"]);
    assert!(repo.status.success(), "{repo:?}");
    let report: serde_json::Value = serde_json::from_slice(&repo.stdout).unwrap();
    assert_eq!(report["summary"]["categories"], 1);
    assert_eq!(report["categories"][0]["name"], "ordinary");
}

#[cfg(unix)]
#[test]
fn inactive_mirror_rejects_migration_backup_alias_before_source_edits() {
    let f = pack_fixture_with_app_source("config.toml");
    let state = f.0.join("state");
    let mirror = state.join("overlay/sub");
    fs::create_dir_all(&mirror).unwrap();
    std::os::unix::fs::symlink(&mirror, state.join("preset-migration-backups")).unwrap();
    let before = upgrade_tree_state(&f.0.join("app"));
    f.run_expect_code(&["preset", "migrate", "app/demo", "--dry-run"], 0);
    let out = f.run_expect_code(&["preset", "migrate", "app/demo", "--yes"], 1);
    assert_stderr_contains(&out, "read-only");
    assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
    assert_eq!(upgrade_tree_state(&f.0.join("app")), before);
}

#[test]
fn migration_removes_matching_hook_tables_and_preserves_the_other_tables() {
    let f = Fixture::new();
    let app = f.0.join("app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("data"), "demo").unwrap();
    let old = "metadata_schema_version=2\ndest='~/.demo'\n[[files]]\nsource='data'\n";
    let keep = "[[post_install]]\ncommand='echo'\nargs=['keep']\n";
    let remove = "[[post_install]]\ncommand='shine'\nargs=['app','artifact','apply','demo']\n";
    fs::write(
        app.join("shine.toml"),
        format!("{old}{remove}{keep}{remove}"),
    )
    .unwrap();
    let result = f.run_no_color(&["preset", "migrate", "app/demo", "--yes", "--format", "json"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(app.join("shine.toml")).unwrap(),
        format!("{old}{keep}")
    );
    let again = f.run_no_color(&[
        "preset",
        "migrate",
        "app/demo",
        "--dry-run",
        "--format",
        "json",
    ]);
    assert!(again.status.success(), "{again:?}");
    let report: serde_json::Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(report["summary"]["changes"], 0);
    assert_eq!(report["summary"]["advisories"], 0);
}

#[test]
fn migration_preserves_ambiguous_recursive_hook_actions() {
    let f = Fixture::new();
    let app = f.0.join("app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("data"), "data").unwrap();
    fs::write(app.join("local.sh"), "# fixture").unwrap();
    for field in ["script='local.sh'", "runtime='bun'"] {
        let original = format!(
            "dest='~/.demo'\n[[post_install]]\ncommand='shine'\nargs=['app','artifact','apply','demo']\n{field}\n[[files]]\nsource='data'\n"
        );
        fs::write(app.join("shine.toml"), &original).unwrap();
        for mode in ["--dry-run", "--yes"] {
            let output =
                f.run_no_color(&["preset", "migrate", "app/demo", mode, "--format", "json"]);
            assert!(!output.status.success(), "{output:?}");
            let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["diagnostics"][0]["code"], "invalid_app_metadata");
            assert_eq!(report["summary"]["changes"], 0);
            assert_eq!(
                fs::read_to_string(app.join("shine.toml")).unwrap(),
                original
            );
            assert!(!f.0.join("state/preset-migration-backups").exists());
        }
    }
}

#[test]
fn migration_blocks_mixed_argument_types_without_removing_the_hook() {
    let f = Fixture::new();
    let app = f.0.join("app/demo");
    fs::create_dir_all(&app).unwrap();
    let original = "metadata_schema_version=2\ndest='~/.demo'\npost_install={command='shine',args=['app','artifact',9,'apply','demo']}\n[[files]]\nsource='data'\n";
    fs::write(app.join("shine.toml"), original).unwrap();
    fs::write(app.join("data"), "demo").unwrap();
    for mode in ["--dry-run", "--yes"] {
        let result = f.run_no_color(&["preset", "migrate", "app/demo", mode, "--format", "json"]);
        assert!(!result.status.success(), "{result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["summary"]["changes"], 0);
        assert_eq!(report["diagnostics"][0]["code"], "invalid_app_metadata");
        assert_eq!(
            fs::read_to_string(app.join("shine.toml")).unwrap(),
            original
        );
        assert!(!f.0.join("state/preset-migration-backups").exists());
    }
}

#[test]
fn app_migration_requires_a_supported_integer_schema_version() {
    let f = Fixture::new();
    let app = f.0.join("app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("data"), "data").unwrap();
    let manifest = app.join("shine.toml");
    let legacy = "dest='~/.demo'\n[[files]]\nsource='data'\n";
    for (version, code) in [
        ("'9'", "invalid_app_metadata"),
        ("2.5", "invalid_app_metadata"),
        ("-1", "invalid_app_metadata"),
        ("0", "unsupported_app_metadata_schema"),
        ("4", "unsupported_app_metadata_schema"),
    ] {
        let original = format!("metadata_schema_version={version}\n{legacy}");
        fs::write(&manifest, &original).unwrap();
        for mode in ["--dry-run", "--yes"] {
            let result =
                f.run_no_color(&["preset", "migrate", "app/demo", mode, "--format", "json"]);
            assert!(!result.status.success(), "{result:?}");
            let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["diagnostics"][0]["code"], code, "{report}");
            assert_eq!(report["summary"]["changes"], 0);
            assert_eq!(fs::read_to_string(&manifest).unwrap(), original);
            assert!(!f.0.join("state/preset-migration-backups").exists());
        }
    }
    for header in ["", "metadata_schema_version=1\n"] {
        fs::write(&manifest, format!("{header}{legacy}")).unwrap();
        let result = f.run_no_color(&[
            "preset",
            "migrate",
            "app/demo",
            "--dry-run",
            "--format",
            "json",
        ]);
        assert!(result.status.success(), "{result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["files"][0]["original_schema_version"], 1);
        assert_eq!(report["files"][0]["candidate_schema_version"], 2);
    }
}

#[test]
fn migration_candidate_uses_the_exact_category_for_its_source_layer() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let base = state.join("presets/app/demo-extra");
    let overlay = f.0.join("overlay/app/demo");
    for dir in [&base, &overlay] {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("shine.toml"),
            "dest='~/.demo'\n[[files]]\nsource='data'\n",
        )
        .unwrap();
    }
    fs::write(base.join("data"), "data").unwrap();
    fs::write(
        state.join("config.toml"),
        "presets_overlay_dir='../overlay'",
    )
    .unwrap();
    let result = f.run_no_color(&["preset", "migrate", "--dry-run", "--format", "json"]);
    assert!(!result.status.success(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let diagnostic = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["target"] == "app/demo" && item["code"].as_str().unwrap().starts_with("candidate_")
        })
        .unwrap();
    assert_eq!(diagnostic["source_layer"], "overlay", "{report}");
    assert_eq!(report["files"].as_array().unwrap().len(), 1);
    assert_eq!(report["files"][0]["target"], "app/demo-extra/shine.toml");
    assert_eq!(report["files"][0]["source_layer"], "external");
}

#[test]
fn migration_requires_configured_roots_before_preview_and_apply() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let first_use = f.run(&["preset", "migrate", "--dry-run", "--format", "json"]);
    assert!(first_use.status.success(), "{first_use:?}");
    assert!(!state.exists());
    let base = state.join("presets/app/demo");
    fs::create_dir_all(&base).unwrap();
    let legacy = b"dest='~/.demo'\n[[files]]\nsource='data'\n";
    fs::write(base.join("shine.toml"), legacy).unwrap();
    fs::write(base.join("data"), b"original").unwrap();
    fs::write(
        state.join("config.toml"),
        "presets_overlay_dir='../missing-overlay'",
    )
    .unwrap();
    for mode in ["--dry-run", "--yes"] {
        let result = f.run(&["preset", "migrate", mode]);
        assert!(!result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("missing-overlay"));
        assert_eq!(fs::read(base.join("shine.toml")).unwrap(), legacy);
        assert!(!state.join("preset-migration-backups").exists());
    }
    fs::write(state.join("config.toml"), "").unwrap();
    fs::write(f.0.join("shine.config.toml"), "broken=[").unwrap();
    let result = f
        .command()
        .env("SHINE_PRESETS", "missing-base")
        .args(["preset", "migrate", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        !result.status.success()
            && String::from_utf8_lossy(&result.stderr).contains("missing-base")
    );
}

#[test]
fn preset_migration_rejects_invalid_source_config_before_preview_or_apply() {
    let f = Fixture::new();
    let app = f.0.join("overlay/app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("shine.toml"),
        "dest='~/.demo'\n[[files]]\nsource='config'\n",
    )
    .unwrap();
    fs::write(app.join("config"), "demo").unwrap();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    let global = state.join("config.toml");
    fs::write(&global, "presets_overlay_dir='../overlay'\n").unwrap();
    let child = f.0.join("project/child");
    fs::create_dir_all(&child).unwrap();
    let project = f.0.join("project/shine.config.toml");

    fs::write(
        &project,
        "presets_dir='../overlay'\npresets_overlay_git=false\nschema_version='unused'\n",
    )
    .unwrap();
    let preview = f.run_in(
        &child,
        &["preset", "migrate", "--dry-run", "--format", "json"],
    );
    assert!(preview.status.success(), "{preview:?}");

    fs::write(&project, "malformed = [").unwrap();
    let ignored = f.run_in(
        &child,
        &["preset", "migrate", "--dry-run", "--format", "json"],
    );
    assert_eq!(ignored.stdout, preview.stdout);
    {
        let path = &global;
        fs::write(path, "presets_dir = [ 'PRIVATE_CONFIG_MARKER'\n").unwrap();
        let before = upgrade_tree_state(&f.0);
        for mode in ["--dry-run", "--yes"] {
            let output = f.run_in(&child, &["preset", "migrate", mode, "--format", "json"]);
            assert!(!output.status.success(), "{output:?}");
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(
                error.contains(path.file_name().unwrap().to_str().unwrap()),
                "{error}"
            );
            assert!(
                error.contains("contents omitted") && !error.contains("PRIVATE_CONFIG_MARKER"),
                "{error}"
            );
            assert_eq!(upgrade_tree_state(&f.0), before);
        }
        fs::remove_file(path).unwrap();
    }
    fs::create_dir(&global).unwrap();
    let output = f.run_in(&child, &["preset", "migrate", "--yes"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("regular file"));
}

#[test]
fn structured_env_tables_allow_global_upgrade_of_another_category() {
    let f = Fixture::new();
    let installed = write_app_fixture(&f, "demo", "demo", &["prefs"]);
    f.cache_stable_version("state");
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    fs::write(installed.with_file_name("prefs"), "updated").unwrap();

    let app = write_app_fixture(&f, "unused", "unused", &["config"]);
    let metadata = fs::read_to_string(&app).unwrap()
        + r#"[files.generator]
script = 'gen.ts'
runtime = 'bun'
when_env = 'URL'
[[files.generator.env]]
source = 'URL'
sensitivity = 'plain'
[artifact]
script = 'build.ts'
runtime = 'bun'
[[artifact.env]]
source = 'TOKEN'
sensitivity = 'secret'
[[post_install]]
command = 'reload'
[[post_install.env]]
source = 'PROFILE'
sensitivity = 'plain'
"#;
    fs::write(&app, &metadata).unwrap();
    for script in ["gen.ts", "build.ts"] {
        fs::write(app.with_file_name(script), "// unused").unwrap();
    }
    let shell = f.0.join("state/presets/shell/tools");
    fs::create_dir_all(&shell).unwrap();
    fs::write(shell.join("run.ts"), "// unused").unwrap();
    fs::write(
        shell.join("shine.toml"),
        "[[files]]\nsource='run.ts'\nruntime='bun'\n[[files.env]]\nsource='TOKEN'\nsensitivity='secret'\n",
    )
    .unwrap();

    f.run_expect_code(&["preset", "validate", "state/presets"], 0);
    let preview = f.run_expect_code(&["preset", "migrate", "--dry-run", "--format", "json"], 0);
    let report: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(report["status"], "current");
    f.run_expect_code(&["upgrade", "--yes"], 0);
    assert_eq!(fs::read(f.0.join("home/demo/prefs")).unwrap(), b"updated");
    assert_eq!(fs::read_to_string(app).unwrap(), metadata);
}

#[test]
fn structured_env_migration_is_explicit_backup_first_and_idempotent() {
    let f = Fixture::new();
    let root = f.0.join("presets");
    let app = root.join("app/demo");
    let shell = root.join("shell/demo");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&shell).unwrap();
    let app_metadata = "metadata_schema_version=2\ndest='~/.demo'\n[artifact]\nscript='build.ts'\nruntime='bun'\nenv=['TOKEN=ALIAS']\n[permissions]\nschema_version=1\nenvironment=[{name='TOKEN',sensitivity='secret'}]\n[[files]]\nsource='config'\n".replace('\n', "\r\n");
    let shell_metadata = "[[files]]\nsource='run.ts'\nruntime='bun'\nenv=['VALUE']\n[files.permissions]\nschema_version=1\nenvironment=[{name='VALUE',sensitivity='plain'}]\n".replace('\n', "\r\n");
    let shell_metadata = shell_metadata.trim_end_matches("\r\n").to_string();
    fs::write(app.join("shine.toml"), &app_metadata).unwrap();
    fs::write(shell.join("shine.toml"), &shell_metadata).unwrap();
    fs::write(app.join("config"), "unchanged").unwrap();
    fs::write(app.join("build.ts"), "console.log(process.env.ALIAS);").unwrap();
    fs::write(shell.join("run.ts"), "console.log(process.env.VALUE);").unwrap();

    let rejected = f
        .command()
        .args(["preset", "validate"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(!rejected.status.success(), "{rejected:?}");
    let report = String::from_utf8(rejected.stdout).unwrap();
    assert!(
        report.contains("shine preset migrate --dry-run"),
        "{report}"
    );
    let preview = f
        .command()
        .args(["preset", "migrate"])
        .arg(&root)
        .args(["--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(preview.status.success(), "{preview:?}");
    assert!(!f.0.join("state").exists());
    assert_eq!(
        fs::read_to_string(app.join("shine.toml")).unwrap(),
        app_metadata
    );

    fs::create_dir_all(f.0.join("state")).unwrap();
    let active = f.0.join("state/presets");
    fs::rename(&root, &active).unwrap();
    let root = active;
    let app = root.join("app/demo");
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=3\n[env]\nVALUE='available'\n",
    )
    .unwrap();
    let unrelated = f
        .command()
        .env("SHINE_PRESETS", &root)
        .args(["env", "get", "VALUE"])
        .output()
        .unwrap();
    assert!(unrelated.status.success(), "{unrelated:?}");
    assert_eq!(
        fs::read_to_string(app.join("shine.toml")).unwrap(),
        app_metadata
    );

    for args in [["app", "list"], ["shell", "list"]] {
        let output = f
            .command()
            .env("SHINE_PRESETS", &root)
            .args(args)
            .output()
            .unwrap();
        let text = combined_output(&output);
        assert!(!output.status.success(), "{text}");
        assert!(text.contains("shine preset migrate --dry-run"), "{text}");
    }
    let applied = f
        .command()
        .args(["preset", "migrate"])
        .arg(&root)
        .args(["--yes", "--format", "json"])
        .output()
        .unwrap();
    assert!(applied.status.success(), "{applied:?}");
    let result: serde_json::Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(result["summary"]["changes"], 2);
    for file in result["files"].as_array().unwrap() {
        let target = file["target"].as_str().unwrap();
        let bytes = fs::read(root.join(target)).unwrap();
        assert_eq!(
            shine_core::digest::sha256_hex(&bytes),
            file["candidate_sha256"]
        );
        assert!(bytes.windows(2).any(|pair| pair == b"\r\n"));
        assert_eq!(bytes.ends_with(b"\r\n"), target.starts_with("app/"));
        assert!(
            !String::from_utf8(bytes)
                .unwrap()
                .replace("\r\n", "")
                .contains('\n')
        );
    }
    let backup =
        f.0.join("state")
            .join(result["backup_set"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(backup.join("app/demo/shine.toml")).unwrap(),
        app_metadata
    );
    assert_eq!(
        fs::read_to_string(backup.join("shell/demo/shine.toml")).unwrap(),
        shell_metadata
    );
    let valid = f
        .command()
        .args(["preset", "validate"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(valid.status.success(), "{valid:?}");
    let repeated = f
        .command()
        .args(["preset", "migrate"])
        .arg(&root)
        .args(["--dry-run", "--format", "json"])
        .output()
        .unwrap();
    assert!(repeated.status.success(), "{repeated:?}");
    let result: serde_json::Value = serde_json::from_slice(&repeated.stdout).unwrap();
    assert_eq!(result["summary"]["changes"], 0);
    assert_eq!(fs::read_to_string(app.join("config")).unwrap(), "unchanged");
    assert!(!f.0.join("state/app-manifest.toml").exists());
}

#[cfg(unix)]
#[test]
fn migration_diff_colors_follow_stdout_and_leave_json_and_sources_unchanged() {
    let fixture = Fixture::new();
    let root = fixture.0.join("presets");
    let category = root.join("shell/demo");
    fs::create_dir_all(&category).unwrap();
    let original = "# control\tcomment\n[[files]]\nsource='run.ts'\nruntime='bun'\nenv=['TOKEN']\n[files.permissions]\nschema_version=1\nenvironment=[{name='TOKEN',sensitivity='secret'}]\n";
    fs::write(category.join("shine.toml"), original).unwrap();
    fs::write(category.join("run.ts"), "throw new Error('must not run');").unwrap();

    for (terminal_stdout, no_color, force_color, json) in [
        (true, false, None, false),
        (true, true, None, false),
        (false, false, None, false),
        (true, false, None, true),
        (false, true, Some("FORCE_COLOR"), false),
        (false, true, Some("CLICOLOR_FORCE"), false),
        (false, true, Some("FORCE_COLOR"), true),
    ] {
        let mut command = fixture.command();
        command
            .args(["preset", "migrate"])
            .arg(&root)
            .arg("--dry-run");
        configure_color(&mut command, no_color, force_color);
        if json {
            command.args(["--format", "json"]);
        }
        let (output, terminal) = output_with_terminal(command, terminal_stdout);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8_lossy(if terminal_stdout {
            &terminal
        } else {
            &output.stdout
        });
        if json {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(report["summary"]["changes"], 1);
            assert!(!text.contains("\x1b["));
            assert!(!text.contains("--- a/"));
        } else {
            for prefix in [
                "--- a/shell/demo/shine.toml",
                "+++ b/shell/demo/shine.toml",
                "@@ ",
                "+env",
                "-env",
            ] {
                assert!(text.contains(prefix), "{text:?}");
            }
            let colored = force_color.is_some() || (terminal_stdout && !no_color);
            assert_eq!(text.contains("\x1b["), colored, "{text:?}");
            if colored {
                for prefix in [
                    "\x1b[36m--- a/",
                    "\x1b[36m+++ b/",
                    "\x1b[36m@@ ",
                    "\x1b[32m+env",
                    "\x1b[31m-env",
                ] {
                    assert!(text.contains(prefix), "{text:?}");
                }
            }
        }
        assert_eq!(
            fs::read_to_string(category.join("shine.toml")).unwrap(),
            original
        );
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn project_migration_keeps_the_global_mirror_read_only() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let app = state.join("overlay/app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        state.join("config.toml"),
        "presets_overlay_git='https://example.invalid/presets.git'\n",
    )
    .unwrap();
    fs::write(
        app.join("shine.toml"),
        "dest='~/.demo'\n[[files]]\nsource='config'\n",
    )
    .unwrap();
    fs::write(app.join("config"), "demo").unwrap();
    fs::write(
        fixture.0.join("shine.config.toml"),
        "presets_dir='state/overlay'\npresets_overlay_dir='team'\n",
    )
    .unwrap();
    fs::create_dir(fixture.0.join("team")).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    for target in [None, Some(&app)] {
        let mut cmd = fixture.command();
        cmd.env("SHINE_CONFIG_DIR", "state")
            .args(["preset", "migrate"]);
        if let Some(path) = target {
            cmd.arg(path);
        }
        let preview = cmd
            .args(["--dry-run", "--format", "json"])
            .output()
            .unwrap();
        assert_eq!(preview.status.code(), Some(1), "{preview:?}");
        let report: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
        assert_eq!(report["summary"]["changes"], 0);
        assert!(
            report["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "managed_overlay_read_only"
                    && d["source_layer"]
                        == if target.is_some() {
                            "external"
                        } else {
                            "overlay"
                        })
        );
    }
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[test]
fn managed_overlay_migration_crlf_preview_is_read_only_and_explains_upstream_publication() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let shell = state.join("overlay/shell/demo");
    fs::create_dir_all(&shell).unwrap();
    fs::create_dir_all(state.join("presets")).unwrap();
    let config = "schema_version=3\npresets_overlay_git='https://example.invalid/presets.git'\n";
    let original = "# unchanged heading\r\n[[files]]\r\nsource='run.ts'\r\nruntime='bun'\r\nenv=['TOKEN']\r\n[files.permissions]\r\nschema_version=1\r\nenvironment=[{name='TOKEN',sensitivity='secret'}]\r\n";
    fs::write(state.join("config.toml"), config).unwrap();
    fs::write(shell.join("shine.toml"), original).unwrap();
    fs::write(shell.join("run.ts"), "throw new Error('must not run');").unwrap();
    for args in [
        vec!["--dry-run"],
        vec!["--yes"],
        vec!["--dry-run", "--format", "json"],
    ] {
        let output = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["preset", "migrate"])
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        if args.contains(&"json") {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(report["summary"]["changes"], 0);
            assert_eq!(report["summary"]["blockers"], 1);
            assert!(report["files"].as_array().unwrap().is_empty());
            assert_eq!(
                report["diagnostics"][0]["code"],
                "managed_overlay_read_only"
            );
            assert!(!text.contains("Preview only"));
            assert!(!text.contains("--- a/"));
        } else {
            assert!(text.contains("0 automatic changes"), "{text}");
            assert!(text.contains("Preview only: update the upstream checkout; this managed overlay will not be changed."), "{text}");
            assert!(
                text.contains(
                    "Commit and push the upstream changes to the configured remote branch"
                ),
                "{text}"
            );
            assert!(text.contains("shine preset pull"));
            assert!(text.contains("Line endings: CRLF (displayed as LF)."));
            assert!(text.contains(" source='run.ts'\n"), "{text:?}");
            assert!(!text.contains("-# unchanged heading"), "{text:?}");
            assert!(!text.contains(r"\r"), "{text:?}");
        }
        assert_eq!(
            fs::read(shell.join("shine.toml")).unwrap(),
            original.as_bytes()
        );
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
        assert!(!state.join("preset-migration-backups").exists());
        assert!(!state.join("trust.toml").exists());
    }
}

#[test]
fn mixed_line_ending_migration_fails_without_initialization_or_source_writes() {
    let fixture = Fixture::new();
    let root = fixture.0.join("presets");
    let app = root.join("app/demo");
    fs::create_dir_all(&app).unwrap();
    let original = "# CRLF heading\r\ndest='~/.demo'\n";
    fs::write(app.join("shine.toml"), original).unwrap();
    for args in [
        ["--dry-run", "--format", "json"],
        ["--yes", "--format", "json"],
    ] {
        let output = fixture
            .command()
            .args(["preset", "migrate"])
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["summary"]["changes"], 0);
        assert_eq!(
            report["diagnostics"][0]["code"],
            "mixed_metadata_line_endings"
        );
        assert_eq!(
            fs::read(app.join("shine.toml")).unwrap(),
            original.as_bytes()
        );
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn broker_lookup_errors_encode_names_without_repairing_or_creating_policies() {
    let (f, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let name = "missing\nFORGED\r\t\u{1b}";
    for args in [
        vec!["env", "broker", "policy", "info", name],
        vec!["env", "broker", "policy", "remove", name],
        vec![
            "env",
            "broker",
            "policy",
            "diff",
            name,
            "--workspace",
            "not-read.toml",
            "--mode",
            "dev",
            "--release-all-declared",
            "--",
            "not-executed",
        ],
    ] {
        let out = f.run_expect_code(&args, 1);
        assert!(out.stdout.is_empty());
        let text = String::from_utf8(out.stderr).unwrap();
        assert_eq!(
            text,
            "Error: policy missing\\nFORGED\\r\\t\\u{1b} does not exist\n"
        );
        assert!(!state.join("ssh-secret-broker.toml").exists());
    }
}

#[test]
fn broker_describe_encodes_source_rows_without_decrypting_or_rewriting_snapshot() {
    let f = Fixture::new();
    let source_name = if cfg!(unix) {
        "source\nFORGED\r\t\u{1b}中文.toml"
    } else {
        "source中文.toml"
    };
    let workspace = f.0.join("shine.workspace.toml");
    let manifest = format!(
        "version=2\n[env]\nfiles=[{}]\n",
        toml::Value::String(source_name.into())
    );
    let source = "version=1\n[secret]\nTOKEN=true\n[payload]\ndata='DESCRIBE_MUST_NOT_DECRYPT'\n";
    fs::write(&workspace, &manifest).unwrap();
    fs::write(f.0.join(source_name), source).unwrap();
    let out = f
        .command()
        .env("NO_COLOR", "1")
        .env_remove("SHINE_SSH_REMOTE_SOCK")
        .env_remove("SHINE_SSH_TOKEN")
        .args(["env", "broker", "describe", "--workspace"])
        .arg(&workspace)
        .args([
            "--mode",
            "dev",
            "--release",
            "TOKEN",
            "--",
            "never-execute-probe",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 5, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(!text.contains("DESCRIBE_MUST_NOT_DECRYPT"));
    assert!(text.contains(&format!(
        "workspace_sha256 = \"{}\"",
        shine_core::digest::sha256_hex(manifest.as_bytes())
    )));
    assert!(text.lines().last().unwrap().ends_with(&format!(
        "{} [\"TOKEN\"]",
        shine_core::digest::sha256_hex(source.as_bytes())
    )));
    assert!(text.contains(r#"argv = ["never-execute-probe"]"#));
    if cfg!(unix) {
        assert!(text.contains(r"source source\nFORGED\r\t\u{1b}中文.toml "));
    }
    assert_eq!(fs::read_to_string(workspace).unwrap(), manifest);
    assert_eq!(fs::read_to_string(f.0.join(source_name)).unwrap(), source);
    assert!(!f.0.join("state/ssh-secret-broker.toml").exists());
}

#[test]
fn broker_policy_skips_missing_sources_but_rejects_unreadable_layers() {
    let f = Fixture::new();
    fs::write(
        f.0.join("shine.workspace.toml"),
        "version=2\n[env]\nfiles=['base.toml','{mode}.toml','app.toml']\n",
    )
    .unwrap();
    let base = "[secret]\r\nTOKEN=true\r\n[payload]\r\ndata='not-decrypted'\r\n";
    let app = "[plain]\nSITE='example'\n";
    fs::write(f.0.join("base.toml"), base).unwrap();
    fs::write(f.0.join("app.toml"), app).unwrap();
    let layer = f.0.join("dev.toml");
    let path = f.0.join("state/ssh-secret-broker.toml");
    let policy = |action: &str, code| {
        let out = f
            .command()
            .args(["env", "broker", "policy", action])
            .args(["--name", "demo", "--ssh-target", "dev"])
            .args(["--workspace", "shine.workspace.toml", "--mode", "dev"])
            .args(["--release", "TOKEN", "--", "never-run"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code != 0 {
            assert_stderr_contains(&out, "dev.toml");
        }
    };

    fs::create_dir(&layer).unwrap();
    policy("add", 1);
    assert!(!path.exists());
    fs::remove_dir(&layer).unwrap();
    policy("add", 0);
    let original = fs::read(&path).unwrap();
    let store: cli::env::broker::PolicyStore = toml::from_slice(&original).unwrap();
    let sources = &store.policies[0].allow[0].sources;
    assert_eq!(sources.len(), 2);
    for (source, (name, bytes)) in sources.iter().zip([("base.toml", base), ("app.toml", app)]) {
        assert_eq!(source.path, name);
        assert_eq!(
            source.sha256,
            shine_core::digest::sha256_hex(bytes.as_bytes())
        );
    }

    fs::create_dir(&layer).unwrap();
    policy("update", 1);
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::remove_dir(&layer).unwrap();
    fs::write(&layer, [0xff]).unwrap();
    policy("update", 1);
    assert_eq!(fs::read(&path).unwrap(), original);

    #[cfg(unix)]
    {
        // A symlink loop fails at open even when the test runner has elevated permissions.
        fs::remove_file(&layer).unwrap();
        std::os::unix::fs::symlink("dev.toml", &layer).unwrap();
        policy("update", 1);
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn broker_describe_rejects_fifo_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    fs::write(
        f.0.join("shine.workspace.toml"),
        "[env]\nfiles=['base.toml','pipe.toml']\n",
    )
    .unwrap();
    fs::write(f.0.join("base.toml"), "[secret]\nTOKEN=true\n").unwrap();
    let fifo = std::ffi::CString::new(f.0.join("pipe.toml").as_os_str().as_bytes()).unwrap();
    // SAFETY: the fixture owns the NUL-terminated path for the duration of the call.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mut command = tokio::process::Command::from(f.command());
    command
        .env_remove("SHINE_SSH_REMOTE_SOCK")
        .env_remove("SHINE_SSH_TOKEN")
        .args(["env", "broker", "describe", "--mode", "dev"])
        .args(["--release", "TOKEN", "--", "never-run"])
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
        .await
        .expect("broker waited for a FIFO writer")
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("regular file") && error.contains("pipe.toml"),
        "{error}"
    );
}

#[test]
fn task_failure_diagnostics_encode_operands_without_changing_registry_or_exit() {
    let (f, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    f.cache_stable_version("state");
    let bad = f.0.join("missing\nFORGED\r\t\u{1b}");
    for cwd in [true, false] {
        let mut manifest = cli::task::manifest::TaskManifest::default();
        manifest.upsert(
            "demo",
            vec![if cwd {
                "unused-program".into()
            } else {
                bad.to_string_lossy().into_owned()
            }],
            if cwd { Some(bad.clone()) } else { None },
        );
        let original = toml::to_string(&manifest).unwrap();
        fs::write(state.join("tasks.toml"), &original).unwrap();
        let out = f.run_expect_code(&["task", "run", "demo"], 1);
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        // The preceding command preview remains literal shell code; inspect only the failure diagnostic.
        let error = stderr.split_once("Error: ").unwrap().1;
        assert!(!error.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert!(
            !error.lines().any(|line| line.starts_with("FORGED")),
            "{stderr:?}"
        );
        assert!(error.contains(r"missing\nFORGED\r\t\u{1b}"));
        assert_eq!(
            fs::read_to_string(state.join("tasks.toml")).unwrap(),
            original
        );
        let saved = f
            .command()
            .env("NO_COLOR", "1")
            .args(["task", "save", "new", "--cwd"])
            .arg(&bad)
            .args(["--", "unused-program"])
            .output()
            .unwrap();
        assert_eq!(saved.status.code(), Some(1), "{saved:?}");
        let error = String::from_utf8(saved.stderr).unwrap();
        assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
        assert!(
            !error.lines().any(|line| line.starts_with("FORGED")),
            "{error:?}"
        );
        assert_eq!(
            fs::read_to_string(state.join("tasks.toml")).unwrap(),
            original
        );
    }
}

#[test]
fn verbose_pull_non_repository_notice_encodes_selected_path() {
    let f = display_path_fixture();
    let state = f.0.join("state");
    fs::create_dir_all(state.join("presets")).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    f.cache_stable_version("state");
    let out = f.run_no_color(&["update", "--pull", "--verbose"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("not a Git repository:") && text.contains("Nothing to pull."));
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(
        !text.lines().any(|line| line.starts_with("FORGED=")),
        "{text:?}"
    );
    assert!(!state.join("presets/.git").exists());
}

#[test]
fn sys_bootstrap_preview_encodes_data_without_executing_or_mutating_inputs() {
    let fixture = display_path_fixture();
    let state = fixture.0.join("state");
    let os = if cfg!(target_os = "linux") {
        fs::read_to_string("/etc/os-release")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("ID="))
            .unwrap()
            .trim_matches('"')
            .to_lowercase()
    } else {
        std::env::consts::OS.to_string()
    };
    let preset = state.join("presets/sys").join(os);
    fs::create_dir_all(&preset).unwrap();
    let profile = "profile\nFORGED=profile\r\t\u{1b}";
    let metadata = format!(
        "version=2\ndefault_profile={}\n[[items]]\nid='probe'\nlabel='Probe'\npermissions={{schema_version=1}}\ndetect={{kind='path',path='$HOME/.missing-probe'}}\ninstall={{kind='script',path='probe.sh'}}\n[profiles.{}]\nitems=['probe']\n",
        toml::Value::String(profile.into()),
        serde_json::to_string(profile).unwrap()
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(
        preset.join("probe.sh"),
        "# Must never execute in this preview\nexit 99\n",
    )
    .unwrap();
    let config = "schema_version=3\n[env]\nPROXY_HOST=\"host\\nFORGED=proxy\\r\\t\\u001b\"\nPROXY_NO_PROXY=\"local\\nFORGED=no_proxy\\r\\t\\u001b\"\n";
    fs::write(state.join("config.toml"), config).unwrap();
    for explicit in [false, true] {
        let mut command = fixture.command();
        command
            .env("NO_COLOR", "1")
            .args(["sys", "bootstrap", "--dry-run", "--proxy"]);
        if explicit {
            command.args(["--preset", profile]);
        }
        let out = command.output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_stderr_contains(&out, "trust");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(
            !text.lines().any(|line| line.starts_with("FORGED=")),
            "{text:?}"
        );
        for expected in [
            r"profile\nFORGED=profile\r\t\u{1b}",
            r"host\nFORGED=proxy\r\t\u{1b}",
            r"local\nFORGED=no_proxy\r\t\u{1b}",
            "requires scoped external-code trust",
        ] {
            assert!(text.contains(expected), "missing {expected}: {text:?}");
        }
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
        assert_eq!(
            fs::read_to_string(preset.join("shine.toml")).unwrap(),
            metadata
        );
        assert!(!state.join("sys-manifest.toml").exists());
        assert!(!state.join("trust.toml").exists());
        assert!(!fixture.0.join("home/.shine").exists());
    }
}

#[cfg(unix)]
#[test]
fn sys_bootstrap_numbered_review_keeps_color_modes_and_requires_approval() {
    for installed in [false, true] {
        let mut expected = None;
        for (terminal_stdout, no_color, force_color) in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (true, true, false),
        ] {
            let fixture = sys_output_fixture();
            let state = fixture.0.join("state");
            if installed {
                use std::os::unix::fs::PermissionsExt;
                let binary = fixture.0.join("home/.local/bin/if");
                fs::create_dir_all(binary.parent().unwrap()).unwrap();
                fs::write(&binary, "#!/bin/sh\nexit 99\n").unwrap();
                fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
            }
            let before = upgrade_tree_state(&state.join("presets"));
            let config_before = fs::read(state.join("config.toml")).unwrap();
            let mut command = fixture.command();
            command
                .args(["sys", "bootstrap", "--", "--help"])
                .env("SHELL", "/bin/zsh");
            configure_color(&mut command, no_color, force_color.then_some("FORCE_COLOR"));
            // stdin stays closed: the real handler must render review and refuse
            // execution, even when stdout is a terminal or color is forced.
            let (output, terminal) = output_with_terminal(command, terminal_stdout);
            assert!(!output.status.success());
            let stdout = String::from_utf8_lossy(if terminal_stdout {
                &terminal
            } else {
                &output.stdout
            });
            let stderr = String::from_utf8_lossy(if terminal_stdout {
                &output.stderr
            } else {
                &terminal
            });
            assert!(
                stderr.contains(
                    "security Plan approval requires an interactive terminal or explicit --yes"
                ),
                "{stderr}\n{stdout}"
            );
            assert_eq!(
                stdout.contains("\x1b["),
                force_color || (terminal_stdout && !no_color),
                "{stdout:?}"
            );
            if force_color || (terminal_stdout && !no_color) {
                let styled = if installed {
                    "\x1b[2m--help\x1b[0m"
                } else {
                    "\x1b[36m--help\x1b[39m"
                };
                assert!(stdout.contains(styled), "{stdout:?}");
            }
            let plain = console::strip_ansi_codes(&stdout)
                .replace('\r', "")
                .replace(fixture.0.to_str().unwrap(), "<fixture>");
            assert!(plain.contains("#   Item"), "{plain}");
            assert!(plain.contains("01  --help"), "{plain}");
            assert!(
                plain.contains("Commands")
                    && plain.contains("Execute")
                    && plain.contains("Installation")
            );
            let row = plain
                .lines()
                .find(|line| line.starts_with("    01  "))
                .unwrap();
            assert_eq!(
                row.split_whitespace().nth(2),
                Some(if installed { "skip" } else { "run" })
            );
            assert_eq!(
                plain.contains("installation skipped; trust requirements retained"),
                installed
            );
            assert_eq!(plain.contains("executes during this operation"), !installed);
            assert!(!plain.contains("(update)"));
            if let Some(expected) = &expected {
                assert_eq!(&plain, expected);
            } else {
                expected = Some(plain);
            }
            // Ordinary CLI startup can initialize maintenance metadata. It must
            // not apply the reviewed bootstrap or change its inputs without consent.
            assert_eq!(upgrade_tree_state(&state.join("presets")), before);
            assert_eq!(fs::read(state.join("config.toml")).unwrap(), config_before);
            for path in [
                "sys-manifest.toml",
                "trust.toml",
                "runtime/sys",
                "sys-operation-journal.toml",
            ] {
                assert!(
                    !state.join(path).exists(),
                    "unexpected bootstrap state: {path}"
                );
            }
            assert!(!fixture.0.join("home/.bashrc").exists());
            assert!(!fixture.0.join("home/.zshrc").exists());
        }
    }
}

#[test]
fn app_lifecycle_display_preserves_raw_destinations_backups_and_exit_policy() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let preset = state.join("presets/app/demo");
    let destination = f.0.join(if cfg!(unix) {
        "destination\nFORGED=path\r\t\u{1b}\\literal中文"
    } else {
        "destination中文"
    });
    fs::create_dir_all(&preset).unwrap();
    fs::create_dir_all(&destination).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    f.cache_stable_version("state");
    let metadata = format!(
        "metadata_schema_version=2\ndest={}\n[[files]]\nsource='config.txt'\nrestart_hint=\"Restart\\nFORGED=hint\\r\\t\\u001b\"\n",
        toml::Value::String(destination.to_str().unwrap().into())
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(preset.join("config.txt"), b"one\n").unwrap();
    let target = destination.join("config.txt");
    let backup = destination.join("config.txt.shine.bak");
    let receipt = state.join("app-manifest.toml");
    fs::write(&target, b"original\n").unwrap();
    let run = |args: &[&str], status| {
        let output = f.run_expect_code(args, status);
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{args:?}: {text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=")),
                "{args:?}: {text:?}"
            );
        }
        String::from_utf8(output.stdout).unwrap()
    };
    let preview = run(&["app", "install", "demo", "--dry-run"], 0);
    for target in ["app/demo", "demo"] {
        assert_eq!(run(&["install", target, "--dry-run"], 0), preview);
    }
    assert!(preview.contains("1 would install"), "{preview}");
    assert_eq!(fs::read(&target).unwrap(), b"original\n");
    assert!(!receipt.exists() && !backup.exists());
    let installed = run(&["app", "install", "demo", "--yes"], 0);
    assert!(installed.contains(r"Restart\nFORGED=hint\r\t\u{1b}"));
    assert!(installed.contains("backups for") && installed.contains("1 backed up"));
    assert_eq!(fs::read(&target).unwrap(), b"one\n");
    assert_eq!(fs::read(&backup).unwrap(), b"original\n");
    let unchanged = run(&["app", "install", "demo", "--yes"], 0);
    assert!(unchanged.contains("already up to date"));
    for (bytes, args) in [
        (
            b"two\n".as_slice(),
            vec!["upgrade", "app/demo", "--yes", "--verbose"],
        ),
        (b"three\n".as_slice(), vec!["upgrade", "--yes"]),
    ] {
        fs::write(preset.join("config.txt"), bytes).unwrap();
        let updated = run(&args, 0);
        assert!(updated.contains(r"Restart\nFORGED=hint\r\t\u{1b}"));
        assert_eq!(fs::read(&target).unwrap(), bytes);
        assert_eq!(fs::read(&backup).unwrap(), b"original\n");
    }
    fs::write(&target, b"user modification\n").unwrap();
    let receipt_before = fs::read(&receipt).unwrap();
    run(&["app", "uninstall", "demo", "--dry-run"], 0);
    assert_eq!(fs::read(&receipt).unwrap(), receipt_before);
    let kept = run(&["app", "uninstall", "demo", "--yes"], 1);
    assert!(kept.contains("Uninstall incomplete") && kept.contains("protected"));
    assert_eq!(fs::read(&target).unwrap(), b"user modification\n");
    assert_eq!(fs::read(&receipt).unwrap(), receipt_before);
    let removed = run(&["app", "uninstall", "demo", "--force", "--yes"], 0);
    assert!(removed.contains("restored"));
    assert_eq!(fs::read(&target).unwrap(), b"original\n");
    assert!(!backup.exists());
    assert_eq!(
        fs::read_to_string(preset.join("shine.toml")).unwrap(),
        metadata
    );
    assert_eq!(fs::read(preset.join("config.txt")).unwrap(), b"three\n");
    let rejected = run(
        &[
            "upgrade",
            "app/missing\nFORGED=target\r\t\u{1b}",
            "--yes",
            "--verbose",
        ],
        1,
    );
    assert!(rejected.starts_with(r"Upgrading app/missing\nFORGED=target\r\t\u{1b}"));
}

#[test]
fn stored_task_names_encode_controls_align_columns_and_retain_lookup_identity() {
    let (f, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    f.cache_stable_version("state");
    let names = ["ascii", "任务", "e\u{301}", "old\nFORGED=name\r\t\u{1b}"];
    let mut manifest = cli::task::manifest::TaskManifest::default();
    for name in names {
        manifest.upsert(
            name,
            vec![env!("CARGO_BIN_EXE_shine").into(), "--version".into()],
            None,
        );
    }
    let original = toml::to_string(&manifest).unwrap();
    fs::write(state.join("tasks.toml"), &original).unwrap();
    let list = f.run_no_color(&["task", "list"]);
    assert!(list.status.success(), "{list:?}");
    let text = String::from_utf8(list.stdout).unwrap();
    assert_eq!(text.lines().count(), names.len() + 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    let mut columns = Vec::new();
    for name in names {
        let info = f.run_no_color(&["task", "info", name]);
        assert!(info.status.success(), "{info:?}");
        let info = String::from_utf8(info.stdout).unwrap();
        assert_eq!(info.lines().count(), 2, "{info:?}");
        let display: String = name
            .chars()
            .flat_map(|ch| {
                if ch.is_control() {
                    ch.escape_debug().collect::<Vec<_>>()
                } else {
                    vec![ch]
                }
            })
            .collect();
        assert!(info.lines().next().unwrap().ends_with(&display), "{info:?}");
        let command = info
            .lines()
            .nth(1)
            .unwrap()
            .strip_prefix("Command")
            .unwrap()
            .trim_start();
        let row = text
            .lines()
            .find(|line| line.starts_with(&display))
            .unwrap();
        columns.push(console::measure_text_width(
            row.strip_suffix(command).unwrap(),
        ));
        let run = f.run_no_color(&["task", "run", name]);
        assert!(run.status.success(), "{run:?}");
        assert!(run.stdout.starts_with(b"shine "), "{run:?}");
        let error = String::from_utf8(run.stderr).unwrap();
        assert_eq!(error.lines().count(), 1, "{error:?}");
        assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
        assert_eq!(
            fs::read_to_string(state.join("tasks.toml")).unwrap(),
            original
        );
    }
    assert!(
        columns.iter().all(|column| *column == columns[0]),
        "{columns:?}"
    );
    let deleted = f
        .command()
        .env("NO_COLOR", "1")
        .args(["task", "delete", names[3]])
        .output()
        .unwrap();
    assert!(deleted.status.success(), "{deleted:?}");
    let text = String::from_utf8(deleted.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    let after: cli::task::manifest::TaskManifest =
        toml::from_str(&fs::read_to_string(state.join("tasks.toml")).unwrap()).unwrap();
    manifest.remove(names[3]);
    assert_eq!(after, manifest);
    for args in [
        vec!["task", "info", names[3]],
        vec!["task", "run", names[3]],
        vec!["task", "delete", names[3]],
        vec!["task", "save", names[3], "--", "never-start"],
    ] {
        let out = f.run(&args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert!(
            !stderr.lines().any(|line| line.starts_with("FORGED=name")),
            "{stderr:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn task_command_displays_round_trip_through_native_powershell_without_changing_execution() {
    let (f, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    f.cache_stable_version("state");
    let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let saved = f
        .command()
        .args(["task", "save", "literal", "--"])
        .arg(&program)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::Out.Write('it''s:$literal:`tick'); exit 17",
        ])
        .output()
        .unwrap();
    assert!(saved.status.success(), "{saved:?}");
    let text = String::from_utf8(saved.stdout).unwrap();
    let display = text.lines().nth(1).unwrap();
    let before = fs::read(state.join("tasks.toml")).unwrap();
    for args in [vec!["task", "info", "literal"], vec!["task", "list"]] {
        let out = f.run(&args);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8(out.stdout).unwrap().contains(display));
    }
    let direct = f.run(&["task", "run", "literal"]);
    assert_eq!(direct.status.code(), Some(17), "{direct:?}");
    assert_eq!(direct.stdout, b"it's:$literal:`tick");
    assert!(String::from_utf8(direct.stderr).unwrap().contains(display));
    let copied = Command::new(&program)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        // PowerShell -Command otherwise maps a native nonzero status to 1.
        .arg(format!("{display}; exit $LASTEXITCODE"))
        .current_dir(&f.0)
        .output()
        .unwrap();
    assert_eq!(copied.status.code(), Some(17), "{display}: {copied:?}");
    assert_eq!(copied.stdout, direct.stdout, "{display}");
    assert!(copied.stderr.is_empty(), "{copied:?}");
    assert_eq!(fs::read(state.join("tasks.toml")).unwrap(), before);
}

#[test]
fn f16_migration_rejects_a_control_file_before_cache_cleanup() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version=0\n").unwrap();
    fs::write(state.join("update-check.json"), "keep").unwrap();
    fs::write(
        state.join("config-write.lock"),
        "version=1\n[env]\nfiles=['base.toml']\n",
    )
    .unwrap();
    let before = upgrade_tree_state(&state);
    let out = f.run_expect_code(
        &["state", "migrate", "--workspace", "state/config-write.lock"],
        1,
    );
    assert_stderr_contains(&out, "reserved");
    assert_eq!(upgrade_tree_state(&state), before);
}

#[test]
fn state_migration_rejects_mirror_edits_before_any_cleanup() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    let mirror = state.join("overlay/sub");
    fs::create_dir_all(&mirror).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=0\ngpg_key_id='old'\n",
    )
    .unwrap();
    fs::write(state.join("update-check.json"), "keep").unwrap();
    fs::write(
        mirror.join("deploy.toml"),
        "version=1\n[env]\nfiles=['base.toml']\n[env.encryption]\nrecipient='alice'\n",
    )
    .unwrap();
    let before = upgrade_tree_state(&state);
    let args = [
        "state",
        "migrate",
        "--workspace",
        "state/overlay/sub/deploy.toml",
    ];
    for args in [args.to_vec(), [&args[..], &["--dry-run"]].concat()] {
        let out = f.run_expect_code(&args, 1);
        assert_stderr_contains(&out, "read-only");
        assert_eq!(upgrade_tree_state(&state), before);
    }
}

#[test]
fn f16_migration_rejects_shared_config_lock_before_cleanup() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    let cache = state.join("update-check.json");
    let project = f.0.join("shine.config.toml");
    fs::write(state.join("config.toml"), "schema_version=0\n").unwrap();
    fs::write(&cache, "keep").unwrap();
    fs::write(&project, "gpg_key_id='alice'\n").unwrap();
    let lock = state.join("config-write.lock");
    let alias = f.0.join("alias");
    fs::write(&lock, "").unwrap();
    fs::hard_link(&lock, &alias).unwrap();
    let before = upgrade_tree_state(&f.0);
    for args in [
        &["state", "migrate", "--dry-run"][..],
        &["state", "migrate"],
    ] {
        let output = f.run_expect_code(args, 1);
        assert_stderr_contains(&output, "multiple links");
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
    fs::remove_file(alias).unwrap();
    f.run_expect_code(&["state", "migrate"], 0);
    assert!(!cache.exists() && lock.is_file());
    assert!(
        fs::read_to_string(project)
            .unwrap()
            .contains("gpg_recipients")
    );
}

#[test]
fn state_migration_previews_all_cleanup_and_final_schema_blockers() {
    for (schema, blocked) in [(0, "update-check.json"), (2, "config-write.lock")] {
        let f = Fixture::for_migration();
        let state = f.0.join("state");
        fs::create_dir_all(state.join(blocked)).unwrap();
        fs::write(
            state.join("config.toml"),
            format!("schema_version={schema}\n"),
        )
        .unwrap();
        fs::write(f.0.join("shine.config.toml"), "gpg_key_id='alice'\n").unwrap();
        let before = upgrade_tree_state(&f.0);
        for args in [
            &["state", "migrate", "--dry-run"][..],
            &["state", "migrate"],
        ] {
            f.run_expect_code(args, 1);
            assert_eq!(upgrade_tree_state(&f.0), before);
        }
    }
}

#[test]
fn local_identity_init_rejects_mirrors_before_creating_directories_or_keygen() {
    let f = Fixture::new();
    for force in [false, true] {
        let mut command = f.command();
        command.env("PATH", f.0.join("tmp")).args([
            "env",
            "secret",
            "identity",
            "init",
            "--output",
            "state/overlay/keys/id.txt",
        ]);
        if force {
            command.arg("--force");
        }
        let out = command.output().unwrap();
        assert_failed_with(&out, "read-only");
        assert!(!f.0.join("state/overlay").exists());
    }
}

#[test]
fn state_migration_skips_unchanged_project_write_locks() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version=0\n").unwrap();
    fs::write(state.join("update-check.json"), "old cache").unwrap();
    let project = f.0.join("shine.config.toml");
    fs::write(&project, "# unchanged\n").unwrap();
    // Make taking this particular write lock fail even on privileged test runners.
    fs::create_dir(f.0.join(".shine.config.toml.shine.lock")).unwrap();
    let preview = f.run_expect_code(&["state", "migrate", "--dry-run"], 0);
    assert!(!String::from_utf8_lossy(&preview.stdout).contains("shine.config.toml"));
    f.run_expect_code(&["state", "migrate"], 0);
    assert_eq!(fs::read_to_string(project).unwrap(), "# unchanged\n");
    assert!(!state.join("update-check.json").exists());
    let config: toml::Table = fs::read_to_string(state.join("config.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(config["schema_version"].as_integer(), Some(3));
}

#[test]
fn state_migration_rejects_an_env_source_as_a_custom_workspace() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version=0\n").unwrap();
    fs::write(state.join("update-check.json"), "old cache").unwrap();
    fs::write(
        f.0.join("shine.workspace.toml"),
        "version=2\n[env]\nfiles=['base.toml']\n",
    )
    .unwrap();
    fs::write(f.0.join("base.toml"), "version=1\n[plain]\nTEST='ok'\n").unwrap();
    let before = upgrade_tree_state(&f.0);
    for dry_run in [true, false] {
        let mut args = vec!["state", "migrate", "--workspace", "base.toml"];
        if dry_run {
            args.push("--dry-run");
        }
        let result = f.run_expect_code(&args, 1);
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(
            error.contains("workspace definition") && error.contains("base.toml"),
            "{error}"
        );
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
}

#[test]
fn state_migration_targets_the_workspace_named_by_the_failing_command() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version=0\n").unwrap();
    let cache = state.join("update-check.json");
    fs::write(&cache, "old cache").unwrap();
    let default = f.0.join("shine.workspace.toml");
    let file = "deploy env.toml";
    let selected = f.0.join(file);
    let original = "version=1\n[env]\nfiles=['base.toml']\n[env.encryption]\nrecipient='alice'\n";
    fs::write(&default, original).unwrap();
    fs::write(&selected, original).unwrap();
    fs::write(f.0.join("base.toml"), "[plain]\nTEST='ok'\n").unwrap();
    let export = [
        "env",
        "workspace",
        "export",
        "--workspace",
        file,
        "--mode",
        "dev",
        "--format",
        "dotenv",
        "--output",
        "out.env",
    ];
    for version in [1, 2] {
        fs::write(
            &selected,
            original.replace("version=1", &format!("version={version}")),
        )
        .unwrap();
        let error = f.run_expect_code(&export, 1);
        let message = String::from_utf8(error.stderr).unwrap();
        let hint = message
            .split("shine state migrate --workspace ")
            .nth(1)
            .expect(&message);
        assert!(hint.contains(file), "{message}");
    }
    fs::write(&selected, original).unwrap();
    for dry_run in [true, false] {
        let mut args = vec!["state", "migrate", "--workspace", "missing.toml"];
        if dry_run {
            args.push("--dry-run");
        }
        f.run_expect_code(&args, 1);
        assert!(cache.is_file());
    }
    let preview = f.run_expect_code(&["state", "migrate", "--workspace", file, "--dry-run"], 0);
    let output = String::from_utf8(preview.stdout).unwrap();
    assert!(
        output.contains(file) && !output.contains("shine.workspace.toml"),
        "{output}"
    );
    assert!(
        !output.contains("Run `shine state migrate` to apply"),
        "{output}"
    );
    assert_eq!(fs::read_to_string(&selected).unwrap(), original);
    assert!(cache.is_file());
    f.run_expect_code(&["state", "migrate", "--workspace", file], 0);
    assert_eq!(fs::read_to_string(default).unwrap(), original);
    f.run_expect_code(&export, 0);
    assert!(
        fs::read_to_string(f.0.join("out.env"))
            .unwrap()
            .contains("TEST=")
    );
}

#[test]
fn state_migration_keeps_comments_on_version_fields() {
    let f = Fixture::for_migration();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    let global = state.join("config.toml");
    let old = "schema_version  =  1 # runtime\nlast_cleared_schema_version = 0   # cleanup\n";
    fs::write(&global, old).unwrap();
    let workspace = f.0.join("shine.workspace.toml");
    let workspace_text = "version  =  1 # workspace format\n[env]\nfiles=['base.toml']\n";
    fs::write(&workspace, workspace_text).unwrap();
    f.run_expect_code(&["state", "migrate"], 0);
    assert_eq!(
        fs::read_to_string(global).unwrap(),
        old.replace(['1', '0'], "3")
    );
    assert_eq!(
        fs::read_to_string(workspace).unwrap(),
        workspace_text.replace('1', "2")
    );
}

#[test]
fn state_migration_rejects_invalid_recipients_before_any_file_changes() {
    let legacy_workspace = "[env]\nencryption={recipient='old'}";
    for schema in [0, 2] {
        for (project, workspace, expected) in [
            (
                "gpg_key_id='project'",
                "[env]\nencryption={recipient='old',gpg_recipients=['new']}",
                "resolve the conflict",
            ),
            (
                "gpg_key_id='project'",
                "[env]\nencryption={recipient=7}",
                "must be a string",
            ),
            (
                "gpg_key_id='project'\ngpg_recipients=['new']",
                legacy_workspace,
                "resolve the conflict",
            ),
            ("gpg_key_id=[]", legacy_workspace, "must be a string"),
            (
                "gpg_recipients='PRIVATE_RECIPIENT'",
                legacy_workspace,
                "gpg_recipients must be an array",
            ),
            (
                "gpg_key_id='project'",
                "[env.encryption]\ngpg_recipients=['PRIVATE_RECIPIENT', 7]",
                "gpg_recipients entries must be strings",
            ),
            (
                "gpg_key_id='project'",
                "[env]\nencryption={gpg_recipients=['PRIVATE_RECIPIENT', 7]}",
                "gpg_recipients entries must be strings",
            ),
        ] {
            let (fixture, state) = Fixture::with_empty_state();
            fs::write(
                state.join("config.toml"),
                format!("schema_version={schema}\ngpg_key_id='global'\n"),
            )
            .unwrap();
            fs::write(state.join("update-check.json"), "cached").unwrap();
            fs::write(fixture.0.join("shine.config.toml"), project).unwrap();
            fs::write(
                fixture.0.join("shine.workspace.toml"),
                format!("version=2\n{workspace}\n"),
            )
            .unwrap();
            let before = upgrade_tree_state(&fixture.0);
            for args in [
                &["state", "migrate", "--dry-run"][..],
                &["state", "migrate"],
            ] {
                let output = fixture.run_expect_code(args, 1);
                assert!(output.stdout.is_empty(), "{output:?}");
                let error = String::from_utf8(output.stderr).unwrap();
                assert!(error.contains(expected), "{error}");
                assert!(!error.contains("PRIVATE_RECIPIENT"), "{error}");
                assert_eq!(upgrade_tree_state(&fixture.0), before);
            }
        }
    }
}

#[test]
fn runtime_migration_notices_encode_paths_without_changing_preview_or_apply_scope() {
    for schema in [0, 2] {
        for preview in [true, false] {
            let f = display_path_fixture();
            let state = f.0.join("state");
            fs::create_dir_all(&state).unwrap();
            let config = format!("schema_version={schema}\ngpg_key_id='global-key'\n");
            let project = "gpg_key_id='project-key'\n";
            let workspace =
                "version=1\n[env]\nfiles=[]\n[env.encryption]\nrecipient='workspace-key'\n";
            for (path, contents) in [
                (state.join("config.toml"), config.as_str()),
                (f.0.join("shine.config.toml"), project),
                (f.0.join("shine.workspace.toml"), workspace),
            ] {
                fs::write(path, contents).unwrap();
            }
            fs::write(
                state.join("update-check.json"),
                b"preserved unless schema cleanup applies",
            )
            .unwrap();
            let mut command = f.command();
            command.env("NO_COLOR", "1").args(["state", "migrate"]);
            if preview {
                command.arg("--dry-run");
            }
            let out = command.output().unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=path")),
                "{text:?}"
            );
            assert!(
                text.contains(if cfg!(unix) {
                    "display\\nFORGED=path\\r\\t\\u{1b}\\literal中文"
                } else {
                    "display中文"
                }),
                "{text:?}"
            );
            if preview {
                assert_eq!(
                    fs::read_to_string(state.join("config.toml")).unwrap(),
                    config
                );
                assert_eq!(
                    fs::read_to_string(f.0.join("shine.config.toml")).unwrap(),
                    project
                );
                assert_eq!(
                    fs::read_to_string(f.0.join("shine.workspace.toml")).unwrap(),
                    workspace
                );
            } else {
                for (path, key) in [
                    (state.join("config.toml"), "global-key"),
                    (f.0.join("shine.config.toml"), "project-key"),
                    (f.0.join("shine.workspace.toml"), "workspace-key"),
                ] {
                    let doc: toml::Value =
                        toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                    let recipients = if path.ends_with("shine.workspace.toml") {
                        &doc["env"]["encryption"]
                    } else {
                        &doc
                    };
                    assert_eq!(
                        recipients["gpg_recipients"],
                        toml::Value::try_from([key]).unwrap()
                    );
                }
            }
            assert_eq!(
                state.join("update-check.json").exists(),
                preview || schema == 2
            );
        }
    }
}

#[test]
fn personal_tasks_ignore_unrelated_project_environment() {
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    fs::write(f.0.join("shine.config.toml"), "").unwrap();
    fs::write(f.0.join("shine.env.toml"), "broken = [").unwrap();
    let command = if cfg!(windows) {
        &["cmd.exe", "/d", "/c", "exit", "7"][..]
    } else {
        &["/bin/sh", "-c", "exit 7"]
    };
    let mut save = vec!["task", "save", "demo", "--cwd", ".", "--"];
    save.extend_from_slice(command);
    f.run_expect_code(&save, 0);
    for args in [&["task", "list"][..], &["task", "info", "demo"]] {
        let out = f.run_expect_code(args, 0);
        assert!(String::from_utf8(out.stdout).unwrap().contains("demo"));
    }
    for args in [&["run", "demo"][..], &["task", "run", "demo"]] {
        f.run_expect_code(args, 7);
    }
    f.run_expect_code(&["task", "delete", "demo"], 0);
    assert!(!state.join("bin").exists());
    assert!(!state.join("presets").exists());
}

#[cfg(unix)]
#[test]
fn config_dir_preserves_trailing_space_for_reads_and_writes() {
    let f = Fixture::new();
    for (dir, name) in [("state", "plain"), ("state ", "spaced")] {
        let path = f.0.join(dir);
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("tasks.toml"),
            format!("[tasks.{name}]\ncommand=['echo']\n"),
        )
        .unwrap();
        fs::write(
            path.join("config.toml"),
            format!("schema_version=3\n[env]\nROOT_NAME='{name}'\n"),
        )
        .unwrap();
        f.cache_stable_version(dir);
    }
    let plain_registry = f.0.join("state/tasks.toml");
    let before = fs::read(&plain_registry).unwrap();
    for (args, expected) in [
        (&["env", "get", "ROOT_NAME"][..], "spaced"),
        (&["task", "info", "spaced"], "spaced"),
        (
            &["task", "save", "written", "--", "echo"],
            "Saved task written",
        ),
    ] {
        let out = f
            .command()
            .args(["--config-dir", "state "])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains(expected),
            "{out:?}"
        );
    }
    assert!(
        fs::read_to_string(f.0.join("state /tasks.toml"))
            .unwrap()
            .contains("written")
    );
    assert_eq!(fs::read(plain_registry).unwrap(), before);
}

#[test]
fn task_registry_parse_failures_stop_reads_writes_and_execution_without_exposing_contents() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    fixture.cache_stable_version("state");
    for contents in [
        "[tasks.demo]\ncommand='TASK_DOCUMENT_CANARY'\n",
        "[tasks.demo]\ncommand=['TASK_DOCUMENT_CANARY'] invalid\n",
    ] {
        fs::write(state.join("tasks.toml"), contents).unwrap();
        for words in [&["run", "de"][..], &["task", "info", "de"]] {
            assert!(complete_words(&fixture, words).is_empty(), "{words:?}");
        }
        for args in [
            vec!["task", "list"],
            vec!["task", "info", "demo"],
            vec!["task", "run", "demo"],
            vec!["run", "demo"],
            vec!["task", "save", "new", "--", "never-start"],
            vec!["task", "delete", "demo"],
        ] {
            let out = fixture.run(&args);
            assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
            assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
            let error = String::from_utf8(out.stderr).unwrap();
            assert!(error.contains("failed to parse tasks.toml"), "{error}");
            assert!(!error.contains("TASK_DOCUMENT_CANARY"), "{error}");
            assert_eq!(
                fs::read_to_string(state.join("tasks.toml")).unwrap(),
                contents
            );
        }
    }
}

#[test]
fn completions_generate_registration_for_each_shell() {
    let fixture = Fixture::new();
    for (shell, registration) in [
        ("bash", "-F _clap_complete_shine shine"),
        (
            "powershell",
            "Register-ArgumentCompleter -Native -CommandName shine",
        ),
        ("zsh", "compdef _clap_dynamic_completer_shine shine"),
    ] {
        let output = fixture
            .command()
            .env_remove("COMPLETE")
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
        let script = String::from_utf8(output.stdout).unwrap();
        assert!(script.contains(registration), "{shell}: {script}");
    }
}

#[cfg(unix)]
#[test]
fn bash_completion_install_registers_and_completes_in_a_fresh_shell() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let f = Fixture::with_cached_version();
    let install = f
        .command()
        .env_remove("COMPLETE")
        .env("SHELL", "/bin/bash")
        .args(["completions", "install"])
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let tools = f.0.join("tools");
    fs::create_dir(&tools).unwrap();
    let shine = tools.join("shine");
    symlink(env!("CARGO_BIN_EXE_shine"), &shine).unwrap();
    let bash = |script: &str| {
        let mut cmd = Command::new("/bin/bash");
        cmd.env_clear();
        let output = f
            .configure(cmd)
            .env("SHELL", "/bin/bash")
            .env("PATH", &tools)
            .args(["--noprofile", "--norc", "-c", script])
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
    };
    // Bash 3.2 can report success sourcing a pipe without registering anything.
    bash(
        r#"
        __shine_completion=personal
        source "$HOME/.bashrc" || exit 1
        [[ $__shine_completion == personal ]] || exit 4
        spec=$(complete -p shine) || exit 2
        handler=${spec#* -F }
        COMP_WORDS=(shine compl)
        COMP_CWORD=1 COMP_TYPE=9
        "${handler%% *}" shine compl shine || exit 3
        [[ " ${COMPREPLY[*]} " == *" completions "* ]]
    "#,
    );

    fs::remove_file(&shine).unwrap();
    fs::write(&shine, "#!/bin/bash\necho 'partial=yes'\nexit 1\n").unwrap();
    fs::set_permissions(&shine, fs::Permissions::from_mode(0o755)).unwrap();
    bash(r#"set -eu; source "$HOME/.bashrc"; [[ -z ${partial+x} ]]"#);
}

#[test]
fn completion_install_encodes_paths_preserving_profile_identity_and_idempotence() {
    for f in [Fixture::new(), display_path_fixture()] {
        let shell = if cfg!(windows) { "pwsh" } else { "/bin/bash" };
        let mut profile_bytes = None;
        for expected in ["updated", "up to date"] {
            let output = f
                .command()
                .env("SHELL", shell)
                .env("NO_COLOR", "1")
                .args(["completions", "install"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert_eq!(text.lines().count(), 3, "{text:?}");
            if cfg!(unix) && f.0.extension().is_some() {
                assert!(!text.contains("run `"), "{text:?}");
            } else {
                assert!(text.contains("run `"), "{text:?}");
            }
            let rows: Vec<_> = text
                .lines()
                .filter(|line| {
                    line.starts_with("Shell Profile") || line.starts_with("Shell Config")
                })
                .collect();
            assert_eq!(rows.len(), 2, "{text:?}");
            for row in rows {
                assert!(row.contains(expected), "{row:?}");
                assert!(!row.contains(['\r', '\t', '\u{1b}']), "{row:?}");
                if cfg!(unix) && f.0.extension().is_some() {
                    assert!(
                        row.contains("display\\nFORGED=path\\r\\t\\u{1b}\\literal中文"),
                        "{row:?}"
                    );
                }
            }
            let profile = fs::read(f.0.join(if cfg!(windows) {
                "state/shell/profile.ps1"
            } else {
                "state/shell/profile.sh"
            }))
            .unwrap();
            let config_path = f.0.join(if cfg!(windows) {
                "home/Documents/PowerShell/Microsoft.PowerShell_profile.ps1"
            } else {
                "home/.bashrc"
            });
            let shell_config = fs::read_to_string(config_path).unwrap();
            if cfg!(unix) && f.0.extension().is_some() {
                assert!(
                    shell_config.contains("display\nFORGED=path\r\t\u{1b}\\literal中文"),
                    "{shell_config:?}"
                );
                assert!(
                    !shell_config.contains("display\\nFORGED=path"),
                    "{shell_config:?}"
                );
            }
            if let Some(previous) = &profile_bytes {
                assert_eq!(&profile, previous);
            }
            profile_bytes = Some(profile);
        }
    }
}

#[test]
fn managed_overlay_info_encodes_fields_and_reports_directory_presence() {
    let f = display_path_fixture();
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    let url = "https://example.invalid/repo\nFORGED=url\r\t\u{1b}\\literal中文";
    let branch = "branch\nFORGED=branch\u{1b}";
    let config = format!(
        "schema_version=3\npresets_overlay_git={}\npresets_overlay_git_branch={}\n",
        toml::Value::String(url.into()),
        toml::Value::String(branch.into())
    );
    fs::write(state.join("config.toml"), &config).unwrap();
    for present in [false, true] {
        if present {
            fs::create_dir(state.join("overlay")).unwrap();
        }
        let output = f
            .command()
            .env("NO_COLOR", "1")
            .env("PATH", "")
            .args(["preset", "overlay", "info"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains("repo\\nFORGED=url\\r\\t\\u{1b}\\literal中文"),
            "{text:?}"
        );
        assert!(text.contains("branch\\nFORGED=branch\\u{1b}"), "{text:?}");
        assert_eq!(text.lines().count(), 4, "{text:?}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        if present {
            assert!(text.contains("Managed directory exists"), "{text:?}");
            assert!(!text.contains("Cloned"), "{text:?}");
        } else {
            assert!(text.contains("Not cloned yet"), "{text:?}");
            assert!(!state.join("overlay").exists());
        }
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
    }
    let mirror = state.join("overlay");
    fs::remove_dir(&mirror).unwrap();
    fs::write(&mirror, b"unrelated file").unwrap();
    let invalid = f
        .command()
        .env("NO_COLOR", "1")
        .env("PATH", "")
        .args(["preset", "overlay", "info"])
        .output()
        .unwrap();
    assert!(
        !invalid.status.success() && invalid.stdout.is_empty(),
        "{invalid:?}"
    );
    let error = String::from_utf8(invalid.stderr).unwrap();
    assert!(
        error.contains("managed overlay must be a regular directory"),
        "{error:?}"
    );
    assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
    assert_eq!(fs::read(&mirror).unwrap(), b"unrelated file");
    fs::remove_file(mirror).unwrap();

    // No Git on PATH: saving the source still precedes a failed synchronization.
    let failed = f
        .command()
        .env("NO_COLOR", "1")
        .env("PATH", "")
        .args([
            "preset", "overlay", "link", "--git", url, "--branch", branch,
        ])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert_stderr_contains(&failed, "saved");
    let text = String::from_utf8(failed.stdout).unwrap();
    assert_eq!(text.lines().count(), 3, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(
        text.contains("repo\\nFORGED=url\\r\\t\\u{1b}\\literal中文"),
        "{text:?}"
    );
    let saved: toml::Value =
        toml::from_str(&fs::read_to_string(state.join("config.toml")).unwrap()).unwrap();
    assert_eq!(saved["presets_overlay_git"].as_str(), Some(url));
    assert_eq!(saved["presets_overlay_git_branch"].as_str(), Some(branch));
}

#[test]
fn managed_overlay_unlink_encodes_retained_path_without_deleting_checkout() {
    let f = display_path_fixture();
    let state = f.0.join("state");
    fs::create_dir_all(state.join("overlay")).unwrap();
    fs::write(state.join("overlay/marker"), b"unrelated checkout content").unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\npresets_overlay_git='https://example.invalid/repo'\n[env]\n# preserve comment\nKEEP='value'\n").unwrap();
    let output = f
        .command()
        .env("NO_COLOR", "1")
        .env("PATH", "")
        .args(["preset", "overlay", "unlink"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 3, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(text.contains("checkout remains at"), "{text:?}");
    let config = fs::read_to_string(state.join("config.toml")).unwrap();
    assert!(config.contains("# preserve comment"));
    let parsed: toml::Value = toml::from_str(&config).unwrap();
    assert!(
        !parsed
            .as_table()
            .unwrap()
            .contains_key("presets_overlay_git")
    );
    assert_eq!(parsed["env"]["KEEP"].as_str(), Some("value"));
    assert_eq!(
        fs::read(state.join("overlay/marker")).unwrap(),
        b"unrelated checkout content"
    );
}

#[test]
fn self_install_encodes_receipts_and_omits_control_path_commands_preserving_target() {
    let f = display_path_fixture();
    let dir = f.0.join("install-dir");
    let dest = dir.join(if cfg!(windows) { "shine.exe" } else { "shine" });
    for on_path in [false, true] {
        let mut command = f.command();
        command
            .env("NO_COLOR", "1")
            .args(["self", "install", "--dest"])
            .arg(&dest);
        if on_path {
            command.env("PATH", &dir);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(text.starts_with("installed to "), "{text:?}");
        if on_path {
            assert!(text.contains("already on PATH"), "{text:?}");
        } else if cfg!(unix) {
            assert!(text.contains("original directory"), "{text:?}");
            assert!(!text.contains("export PATH="), "{text:?}");
        }
        let config: toml::Value =
            toml::from_str(&fs::read_to_string(f.0.join("state/config.toml")).unwrap()).unwrap();
        assert_eq!(
            PathBuf::from(config["self_install_dest"].as_str().unwrap()),
            dest
        );
        assert!(dest.is_file());
    }
}

#[test]
fn migration_backup_notice_encodes_path_preserving_backup_and_json_report() {
    for json in [false, true] {
        let f = display_path_fixture();
        let state = f.0.join("state");
        let app = f.0.join("source/app/demo");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir(&state).unwrap();
        fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
        let original = "dest='~/.demo'\n[[files]]\nsource='config.toml'\ntarget='config.toml'\n";
        fs::write(app.join("shine.toml"), original).unwrap();
        fs::write(app.join("config.toml"), b"unrelated payload").unwrap();
        let output = f
            .command()
            .env("NO_COLOR", "1")
            .args(["preset", "migrate"])
            .arg(f.0.join("source"))
            .args(["--yes", "--format", if json { "json" } else { "text" }])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        let backup = if json {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(report["status"], "applied");
            state.join(report["backup_set"].as_str().unwrap())
        } else {
            assert!(
                text.lines().any(|line| line.starts_with("Backup: ")),
                "{text:?}"
            );
            fs::read_dir(state.join("preset-migration-backups"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path()
        };
        assert_eq!(
            fs::read_to_string(backup.join("app/demo/shine.toml")).unwrap(),
            original
        );
        let migrated: toml::Value =
            toml::from_str(&fs::read_to_string(app.join("shine.toml")).unwrap()).unwrap();
        assert_eq!(migrated["metadata_schema_version"].as_integer(), Some(2));
        assert_eq!(
            fs::read(app.join("config.toml")).unwrap(),
            b"unrelated payload"
        );
        assert_eq!(
            fs::read(state.join("config.toml")).unwrap(),
            b"schema_version=3\n"
        );
    }
}

#[test]
fn secretless_seal_encodes_result_path_without_tools_or_changing_plain_values() {
    let f = display_path_fixture();
    let state = f.0.join("state");
    let tools = f.0.join("empty-tools");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&tools).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let source = f.0.join("env.public");
    fs::write(&source, "[plain]\nVALUE='PUBLIC_SOURCE_CANARY'\n").unwrap();
    let output = f
        .command()
        .env("NO_COLOR", "1")
        .env("PATH", tools)
        .args(["env", "secret", "seal"])
        .arg(&source)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(text.starts_with("sealed "), "{text:?}");
    assert!(!text.contains("PUBLIC_SOURCE_CANARY"), "{text:?}");
    let sealed: toml::Value = toml::from_str(&fs::read_to_string(source).unwrap()).unwrap();
    assert_eq!(
        sealed["plain"]["VALUE"].as_str(),
        Some("PUBLIC_SOURCE_CANARY")
    );
    assert_eq!(sealed["payload"]["data"].as_str(), Some(""));
    assert_eq!(
        fs::read(state.join("config.toml")).unwrap(),
        b"schema_version=3\n"
    );
}

#[test]
fn init_encodes_prompt_and_result_preserving_consent_and_project_path() {
    use std::io::Write as _;
    let fixture = Fixture::new();
    let work = fixture.0.join(if cfg!(unix) {
        "work\nFORGED=init\r\t\u{1b}\\literal中文"
    } else {
        "work中文"
    });
    fs::create_dir(&work).unwrap();
    let mut denied = fixture
        .command()
        .current_dir(&work)
        .env("NO_COLOR", "1")
        .arg("init")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    denied.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let denied = denied.wait_with_output().unwrap();
    assert_eq!(denied.status.code(), Some(0), "{denied:?}");
    assert!(denied.stderr.is_empty(), "{denied:?}");
    let prompt = String::from_utf8(denied.stdout).unwrap();
    assert!(prompt.ends_with("[y/N] Init cancelled.\n"), "{prompt:?}");
    assert_eq!(prompt.lines().count(), 1, "{prompt:?}");
    assert!(!work.join("shine.config.toml").exists());
    let yes = fixture
        .command()
        .current_dir(&work)
        .env("NO_COLOR", "1")
        .args(["init", "--yes"])
        .output()
        .unwrap();
    assert_eq!(yes.status.code(), Some(0), "{yes:?}");
    assert!(yes.stderr.is_empty(), "{yes:?}");
    let text = String::from_utf8(yes.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    if cfg!(unix) {
        assert!(
            prompt.contains("work\\nFORGED=init\\r\\t\\u{1b}\\literal中文"),
            "{prompt:?}"
        );
        assert!(
            text.contains("work\\nFORGED=init\\r\\t\\u{1b}\\literal中文/shine.config.toml"),
            "{text:?}"
        );
    }
    let config: toml::Value =
        toml::from_str(&fs::read_to_string(work.join("shine.config.toml")).unwrap()).unwrap();
    assert!(config["env"].as_table().unwrap().is_empty());
    assert!(config.get("presets_dir").is_none());
    let original = fs::read(work.join("shine.config.toml")).unwrap();
    let child = work.join("nested");
    fs::create_dir(&child).unwrap();
    for cwd in [&work, &child] {
        let refused = fixture
            .command()
            .current_dir(cwd)
            .env("NO_COLOR", "1")
            .args(["init", "--yes"])
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        assert!(refused.stdout.is_empty());
        let text = String::from_utf8(refused.stderr).unwrap();
        assert!(text.contains("already under a shine project"));
        assert!(
            !text.contains(['\r', '\t', '\u{1b}']) && !text.contains("\nFORGED"),
            "{text:?}"
        );
        assert_eq!(fs::read(work.join("shine.config.toml")).unwrap(), original);
        assert!(!child.join("shine.config.toml").exists());
    }
    assert!(!fixture.0.join("state/config.toml").exists());
}

#[test]
fn preset_scaffolding_ignores_runtime_config_and_creates_no_state() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "").unwrap();
    fs::write(fixture.0.join("shine.env.toml"), "broken = [").unwrap();
    for (args, path) in [
        (["preset", "new", "app"], "shine.toml"),
        (["preset", "copy", "app/git"], "app/git/shine.toml"),
    ] {
        fixture.run_expect_code(&args, 0);
        let contents = fs::read_to_string(fixture.0.join(path)).unwrap();
        toml::from_str::<toml::Table>(&contents).unwrap();
        assert!(!fixture.0.join("state").exists());
    }
    // Export has its own runtime preflight. Only its user source is relevant.
    fixture.run_expect_code(&["preset", "export", "out"], 0);
    assert!(fixture.0.join("out/env.toml").is_file());
    assert_eq!(
        fs::read(fixture.0.join("shine.env.toml")).unwrap(),
        b"broken = ["
    );
    fs::write(
        fixture.0.join("state/config.toml"),
        "presets_overlay_dir = [",
    )
    .unwrap();
    let before = upgrade_tree_state(&fixture.0);
    let export = fixture.run_expect_code(&["preset", "export", "blocked"], 1);
    assert_stderr_contains(&export, "config.toml");
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[cfg(unix)]
fn limit_file_size(command: &mut Command, bytes: libc::rlim_t) {
    use std::os::unix::process::CommandExt;
    // Limit only the CLI child so a partial write fails with an I/O error.
    unsafe {
        command.pre_exec(move || {
            let limit = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR
                || libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(unix)]
#[test]
fn preset_new_write_failure_preserves_both_existing_and_absent_templates() {
    let fixture = Fixture::new();
    let work = fixture.0.join("work");
    fs::create_dir(&work).unwrap();
    let path = work.join("shine.toml");
    let original = b"original template\n";
    for force in [false, true] {
        let mut command = fixture.command();
        command.current_dir(&work).args(["preset", "new", "app"]);
        if force {
            fs::write(&path, original).unwrap();
            command.arg("--force");
        }
        limit_file_size(&mut command, 128);
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_stderr_contains(&output, "shine.toml");
        assert_eq!(fs::read_dir(&work).unwrap().count(), usize::from(force));
        if force {
            assert_eq!(fs::read(&path).unwrap(), original);
        }
    }
}

#[test]
fn preset_new_encodes_paths_preserving_template_and_force_policy() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    for kind in ["app", "shell", "sys"] {
        let work = fixture.0.join(format!(
            "{kind}{}",
            if cfg!(unix) {
                "\nFORGED=template\r\t\u{1b}\\literal中文"
            } else {
                "中文"
            }
        ));
        fs::create_dir(&work).unwrap();
        let created = fixture
            .command()
            .current_dir(&work)
            .env("NO_COLOR", "1")
            .args(["preset", "new", kind])
            .output()
            .unwrap();
        assert_eq!(created.status.code(), Some(0), "{created:?}");
        assert!(created.stderr.is_empty(), "{created:?}");
        let text = String::from_utf8(created.stdout).unwrap();
        assert!(
            text.starts_with(&format!("Created {kind} preset template: ")),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 1, "{text:?}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        if cfg!(unix) {
            assert!(
                text.contains("\\nFORGED=template\\r\\t\\u{1b}\\literal中文/shine.toml"),
                "{text:?}"
            );
        }
        let path = work.join("shine.toml");
        let template = fs::read(&path).unwrap();
        fs::write(&path, b"unrelated user content\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        let refused = fixture.run_in(&work, &["preset", "new", kind]);
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        assert!(refused.stdout.is_empty(), "{refused:?}");
        let error = String::from_utf8(refused.stderr).unwrap();
        assert!(
            error.contains("use --force to overwrite"),
            "{kind}: {error}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"unrelated user content\n");
        let forced = fixture
            .command()
            .current_dir(&work)
            .env("NO_COLOR", "1")
            .args(["preset", "new", kind, "--force"])
            .output()
            .unwrap();
        assert_eq!(forced.status.code(), Some(0), "{forced:?}");
        assert!(forced.stderr.is_empty(), "{forced:?}");
        let text = String::from_utf8(forced.stdout).unwrap();
        assert!(
            text.starts_with(&format!("Updated {kind} preset template: ")),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 1, "{text:?}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
        assert_eq!(fs::read(path).unwrap(), template);
    }
    assert_eq!(
        fs::read(state.join("config.toml")).unwrap(),
        b"schema_version = 3\n"
    );
}

#[cfg(unix)]
#[test]
fn preset_new_rejects_dangling_metadata_links_for_every_kind() {
    let fixture = Fixture::new();
    for kind in ["app", "shell", "sys"] {
        let work = fixture.0.join(kind);
        fs::create_dir(&work).unwrap();
        let path = work.join("shine.toml");
        let referent = fixture.0.join(format!("{kind}-unrelated.toml"));
        std::os::unix::fs::symlink(&referent, &path).unwrap();

        let output = fixture.run_in(&work, &["preset", "new", kind]);

        assert_eq!(output.status.code(), Some(1), "{kind}: {output:?}");
        assert!(output.stdout.is_empty(), "{kind}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("shine.toml already exists; use --force to overwrite"),
            "{kind}: {output:?}"
        );
        assert_eq!(fs::read_link(&path).unwrap(), referent);
        assert!(!referent.exists());
    }
}

#[test]
fn task_run_rejects_missing_or_empty_saved_program_before_appending_arguments() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(
        state.join("tasks.toml"),
        "[tasks.missing]\ncommand = []\n[tasks.empty]\ncommand = ['']\n",
    )
    .unwrap();

    for name in ["missing", "empty"] {
        let marker = format!("{name}.marker");
        let output = fixture.run_no_color(&[
            "run",
            name,
            "--",
            "git",
            "config",
            "--file",
            &marker,
            "probe.ran",
            "true",
        ]);
        assert!(!output.status.success(), "{name}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("Task {name} has no command to run.")),
            "{name}: {output:?}"
        );
        assert!(!fixture.0.join(marker).exists(), "{name} ran the probe");
    }
}

#[test]
fn f02_proxy_relative_runtime_keeps_first_global_schema() {
    let fixture = Fixture::new();
    fixture.run_expect_code(
        &[
            "--config-dir",
            "relative",
            "env",
            "proxy",
            "install",
            "rustc",
            "--with",
            "RUST_LOG",
        ],
        0,
    );
    let text = fs::read_to_string(fixture.0.join("relative/config.toml")).unwrap();
    let table: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        table["schema_version"].as_integer(),
        Some(i64::from(cli::config::CURRENT_RUNTIME_SCHEMA_VERSION))
    );
    assert!(!fixture.0.join("state/config.toml").exists());
}

#[test]
fn relative_config_dir_keeps_nested_tasks_in_selected_registry_after_cwd_change() {
    let fixture = Fixture::new();
    let work = fixture.0.join("work");
    fs::create_dir(&work).unwrap();

    for (state, marker) in [("state", "outer"), ("work/state", "work")] {
        fixture.cache_stable_version(state);
        #[cfg(windows)]
        let probe = ["cmd.exe", "/d", "/c", &format!("echo {marker}& cd")];
        #[cfg(not(windows))]
        let probe = ["sh", "-c", &format!("echo {marker} && pwd -P")];
        let output = fixture
            .command()
            .args(["--config-dir", state, "task", "save", "inner", "--"])
            .args(probe)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let direct = fixture.run_expect_code(&["--config-dir", state, "run", "inner"], 0);
        assert_eq!(
            std::str::from_utf8(&direct.stdout).unwrap().lines().next(),
            Some(marker)
        );
    }

    fixture.run_expect_code(
        &[
            "--config-dir",
            "state",
            "task",
            "save",
            "wrapper",
            "--cwd",
            "work",
            "--",
            env!("CARGO_BIN_EXE_shine"),
            "run",
            "inner",
        ],
        0,
    );
    for (env, flags) in [
        ("work/state", &["--config-dir", "state"][..]),
        ("state", &[]),
    ] {
        let nested = fixture
            .command()
            .env("SHINE_CONFIG_DIR", env)
            .args(flags)
            .args(["run", "wrapper"])
            .output()
            .unwrap();
        assert!(nested.status.success(), "{nested:?}");
        let mut lines = std::str::from_utf8(&nested.stdout).unwrap().lines();
        assert_eq!(lines.next(), Some("outer"));
        assert_eq!(
            fs::canonicalize(lines.next().unwrap()).unwrap(),
            fs::canonicalize(&work).unwrap()
        );
        assert_eq!(lines.next(), None);
    }
}

#[test]
fn nested_task_keeps_preset_override_but_discovers_project_in_task_cwd() {
    let f = Fixture::with_cached_version();
    for (dir, name) in [("", "outer"), ("work", "inner")] {
        let root = f.0.join(dir);
        let category = root.join("source/app").join(name);
        fs::create_dir_all(&category).unwrap();
        fs::write(category.join("config"), name).unwrap();
        fs::write(
            root.join("shine.config.toml"),
            format!("[env]\nWHERE='{name}'\n"),
        )
        .unwrap();
    }
    let run = |name: &str, args: &[&str]| {
        let saved = f
            .command()
            .args([
                "task",
                "save",
                name,
                "--cwd",
                "work",
                "--",
                env!("CARGO_BIN_EXE_shine"),
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(saved.status.success(), "{saved:?}");
        let output = f
            .command()
            .env("SHINE_PRESETS", "source")
            .env("NO_COLOR", "1")
            .args(["run", name])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let list = run("list-source", &["app", "list"]);
    let mut categories = list.lines().map(str::trim);
    assert!(categories.clone().any(|s| s == "outer"), "{list}");
    assert!(!categories.any(|s| s == "inner"), "{list}");
    assert_eq!(
        run("read-project", &["env", "get", "WHERE"]).trim(),
        "inner"
    );
}

#[cfg(unix)]
#[test]
fn dot_preset_override_preserves_whitespace_in_the_calling_directory() {
    let f = Fixture::with_cached_version();
    let cwd = f.0.join("project ");
    for (dir, name) in [("project ", "selected"), ("project", "neighbor")] {
        let category = f.0.join(dir).join("app").join(name);
        fs::create_dir_all(&category).unwrap();
        fs::write(category.join("config"), name).unwrap();
    }
    fs::write(cwd.join("shine.config.toml"), "").unwrap();
    fs::create_dir(cwd.join("child")).unwrap();
    let saved = f.run_in(
        &cwd,
        &[
            "task",
            "save",
            "nested",
            "--cwd",
            "child",
            "--",
            env!("CARGO_BIN_EXE_shine"),
            "app",
            "list",
        ],
    );
    assert!(saved.status.success(), "{saved:?}");
    for value in [".", "./", " . "] {
        let command = || {
            let mut cmd = f.command();
            cmd.current_dir(&cwd)
                .env("SHINE_PRESETS", value)
                .env("NO_COLOR", "1");
            cmd
        };
        for args in [["app", "list"], ["run", "nested"]] {
            let out = command().args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let list = String::from_utf8(out.stdout).unwrap();
            assert!(list.lines().any(|line| line.trim() == "selected"), "{list}");
            assert!(!list.contains("neighbor"), "{list}");
        }
        let names = complete_command(&mut command(), &["app", "info", ""]);
        assert!(names.iter().any(|n| n == "selected"), "{names:?}");
        assert!(!names.iter().any(|n| n == "neighbor"), "{names:?}");
    }
}

#[cfg(unix)]
#[test]
fn tilde_overrides_reject_lossy_home_only_when_expanded() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    let home = f.0.join(std::ffi::OsStr::from_bytes(b"home-\xff"));
    for registry in ["state", "home-\u{fffd}/selected"] {
        f.cache_stable_version(registry);
        fs::write(
            f.0.join(registry).join("tasks.toml"),
            "[tasks.demo]\ncommand=['echo']\n",
        )
        .unwrap();
    }
    let command = || {
        let mut cmd = f.command();
        cmd.env_remove("SUDO_USER").env("HOME", &home);
        cmd
    };
    for key in ["--config-dir", "SHINE_CONFIG_DIR", "SHINE_PRESETS"] {
        let mut cmd = command();
        let mut words = Vec::new();
        if key == "--config-dir" {
            words.extend([key, "~/selected"]);
        } else {
            cmd.env(key, "~/selected");
        }
        words.extend(["task", "info", ""]);
        let names = complete_command(&mut cmd, &words);
        assert!(!names.iter().any(|n| n == "demo"), "{key}: {names:?}");
        let mut cmd = command();
        if key != "--config-dir" {
            cmd.env(key, "~/selected");
        }
        *words.last_mut().unwrap() = "demo";
        let out = cmd.args(&words).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{key}: {out:?}");
        assert_stderr_contains(&out, key);
    }
    for value in ["state", f.0.join("state").to_str().unwrap()] {
        let out = command()
            .env("SHINE_CONFIG_DIR", value)
            .args(["task", "info", "demo"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

#[cfg(unix)]
#[test]
fn invalid_path_overrides_never_fall_back_to_another_registry_or_source() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    for key in ["SHINE_CONFIG_DIR", "SHINE_PRESETS"] {
        let out = f
            .command()
            .env(key, std::ffi::OsStr::from_bytes(b"bad-\xff"))
            .args(["app", "list"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_stderr_contains(&out, key);
        assert!(!f.0.join("home/.shine").exists());
        assert!(!f.0.join("state").exists());
    }
}

#[cfg(unix)]
#[test]
fn default_registry_aliases_preserve_task_identity_without_initializing_presets() {
    let f = Fixture::new();
    let state = f.0.join("home/.shine");
    f.cache_stable_version("home/.shine");
    std::os::unix::fs::symlink(&state, f.0.join("alias")).unwrap();
    fs::write(state.join("tasks.toml"), "[tasks.demo]\ncommand=['echo']\n").unwrap();
    for (env, args) in [
        (None, &[][..]),
        (Some("alias"), &[]),
        (Some("other"), &["--config-dir", "~/.shine"]),
    ] {
        let mut cmd = f.command();
        cmd.env_remove("SUDO_USER").env_remove("SHINE_CONFIG_DIR");
        if let Some(env) = env {
            cmd.env("SHINE_CONFIG_DIR", env);
        }
        let out = cmd
            .args(args)
            .args(["task", "info", "demo"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    assert!(!state.join("presets").exists());
    assert!(!state.join("config.toml").exists());
    assert!(!f.0.join("other").exists());
}

#[cfg(unix)]
#[test]
fn task_propagates_child_signal_as_exit_code() {
    let f = Fixture::with_cached_version();
    f.run_expect_code(
        &[
            "task",
            "save",
            "signal",
            "--",
            "/bin/sh",
            "-c",
            "kill -TERM $$",
        ],
        0,
    );
    f.run_expect_code(&["run", "signal"], 128 + libc::SIGTERM);
}

#[test]
fn task_cwd_display_escapes_controls_while_child_output_and_exit_stay_raw() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let cwd = fixture.0.join("work\nFORGED=cwd\r\t\u{1b}");
    let mut manifest = cli::task::manifest::TaskManifest::default();
    manifest.upsert("probe", vec!["never-run".into()], Some(cwd.clone()));
    let original = toml::to_string(&manifest).unwrap();
    fs::write(state.join("tasks.toml"), &original).unwrap();
    let encoded = "work\\nFORGED=cwd\\r\\t\\u{1b}";
    let info = fixture.run_expect_code(&["task", "info", "probe"], 0);
    assert!(info.stderr.is_empty(), "{info:?}");
    let text = String::from_utf8(info.stdout).unwrap();
    assert!(text.contains(encoded), "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert_eq!(
        fs::read_to_string(state.join("tasks.toml")).unwrap(),
        original
    );
    #[cfg(unix)]
    {
        fs::create_dir(&cwd).unwrap();
        let cwd = fs::canonicalize(&cwd).unwrap();
        let saved = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["task", "save", "probe", "--force", "--cwd"])
            .arg(&cwd)
            .args(["--", "/bin/sh", "-c", "pwd -P; exit 7"])
            .output()
            .unwrap();
        assert_eq!(saved.status.code(), Some(0), "{saved:?}");
        assert!(saved.stderr.is_empty(), "{saved:?}");
        let text = String::from_utf8(saved.stdout).unwrap();
        assert!(text.contains(encoded), "{text:?}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        let before = fs::read(state.join("tasks.toml")).unwrap();
        let manifest: cli::task::manifest::TaskManifest =
            toml::from_str(std::str::from_utf8(&before).unwrap()).unwrap();
        assert_eq!(manifest.get("probe").unwrap().cwd.as_ref(), Some(&cwd));
        let run = fixture.run_expect_code(&["task", "run", "probe"], 7);
        let expected = format!("{}\n", cwd.display()).into_bytes();
        assert_eq!(run.stdout, expected);
        let stderr = String::from_utf8(run.stderr).unwrap();
        assert!(stderr.contains(encoded), "{stderr:?}");
        assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert_eq!(fs::read(state.join("tasks.toml")).unwrap(), before);
    }
}

#[test]
fn state_migration_rejects_invalid_documents_before_cleanup_or_writes() {
    for schema in [0, 2] {
        for (name, contents, message) in [
            (
                "shine.config.toml",
                "[env]\nTOKEN = \"PRIVATE_MIGRATION_CANARY_UNCLOSED\n",
                "invalid migration TOML syntax",
            ),
            (
                "shine.workspace.toml",
                "[env]\nTOKEN = \"PRIVATE_MIGRATION_CANARY_UNCLOSED\n",
                "invalid migration TOML syntax",
            ),
            (
                "shine.workspace.toml",
                "version=2\nenv='PRIVATE_MIGRATION_CANARY'\n",
                "workspace env must be a table",
            ),
            (
                "shine.workspace.toml",
                "version=2\n[env]\nencryption='PRIVATE_MIGRATION_CANARY'\n",
                "workspace env.encryption must be a table",
            ),
        ] {
            for dry_run in [false, true] {
                let fixture = display_path_fixture();
                fixture.init_migration_files();
                let state = fixture.0.join("state");
                fs::create_dir(&state).unwrap();
                let config = state.join("config.toml");
                let original =
                    format!("schema_version = {schema}\ngpg_key_id = 'fixture@example.invalid'\n");
                fs::write(&config, &original).unwrap();
                let cache = state.join("update-check.json");
                fs::write(&cache, b"preserve-cache").unwrap();
                let malformed = fixture.0.join(name);
                fs::write(&malformed, contents).unwrap();
                let mut command = fixture.command();
                command.env_remove("SUDO_USER").args(["state", "migrate"]);
                if dry_run {
                    command.arg("--dry-run");
                }
                let result = command.output().unwrap();
                assert_eq!(result.status.code(), Some(1), "{result:?}");
                assert!(result.stdout.is_empty(), "{result:?}");
                let diagnostic = String::from_utf8(result.stderr).unwrap();
                assert!(diagnostic.contains(name), "{diagnostic}");
                assert!(
                    !diagnostic.contains(['\r', '\t', '\u{1b}'])
                        && !diagnostic.contains("\nFORGED"),
                    "{diagnostic:?}"
                );
                assert!(diagnostic.contains(message), "{diagnostic}");
                assert!(
                    !diagnostic.contains("PRIVATE_MIGRATION_CANARY"),
                    "{diagnostic}"
                );
                assert!(!diagnostic.contains("TOKEN ="), "{diagnostic}");
                assert_eq!(fs::read(&config).unwrap(), original.as_bytes());
                assert_eq!(fs::read(&cache).unwrap(), b"preserve-cache");
                assert_eq!(fs::read(&malformed).unwrap(), contents.as_bytes());
                assert_eq!(fs::read_dir(&state).unwrap().count(), 2);
            }
        }
    }
}

#[test]
fn state_migration_accepts_workspace_without_encryption_settings() {
    for contents in [
        "version=2\n",
        "version=2\n[env]\n",
        "version=2\n[env.encryption]\n",
        "version=2\nenv={ encryption={} }\n",
    ] {
        let fixture = Fixture::for_migration();
        let state = fixture.0.join("state");
        fs::create_dir(&state).unwrap();
        let original = b"schema_version=3\nlast_cleared_schema_version=3\n";
        fs::write(state.join("config.toml"), original).unwrap();
        let workspace = fixture.0.join("shine.workspace.toml");
        fs::write(&workspace, contents).unwrap();
        for dry_run in [true, false] {
            let mut command = fixture.command();
            command.env_remove("SUDO_USER").args(["state", "migrate"]);
            if dry_run {
                command.arg("--dry-run");
            }
            let result = command.output().unwrap();
            assert_eq!(result.status.code(), Some(0), "{result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            assert!(String::from_utf8_lossy(&result.stdout).contains("already current"));
            assert_eq!(fs::read(state.join("config.toml")).unwrap(), original);
            assert_eq!(fs::read(&workspace).unwrap(), contents.as_bytes());
            assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
        }
    }
}

#[test]
fn preset_links_reject_unrepresentable_operands_before_alias_selection_or_creation() {
    #[cfg(unix)]
    let component = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"source-\xff".to_vec())
    };
    #[cfg(windows)]
    let component = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[b's' as u16, 0xd800])
    };
    for args in [vec!["preset", "link"], vec!["preset", "overlay", "link"]] {
        for create in [false, true] {
            for alias_exists in [true, false] {
                let (fixture, state) = Fixture::with_empty_state();
                let config = state.join("config.toml");
                let before = b"schema_version = 3\n# unrelated setting\n[env]\nKEY = 'unchanged'\n";
                fs::write(&config, before).unwrap();
                let raw = fixture.0.join(&component);
                let alias = fixture.0.join(component.to_string_lossy().as_ref());
                if alias_exists {
                    fs::create_dir_all(&alias).unwrap();
                    fs::write(alias.join("marker"), "sibling").unwrap();
                }
                let mut command = fixture.command();
                command.env("NO_COLOR", "1").args(&args).arg(&raw);
                if create {
                    command.arg("--create");
                }
                let result = command.output().unwrap();
                assert_eq!(
                    result.status.code(),
                    Some(1),
                    "{args:?} create={create} alias={alias_exists}: {result:?}"
                );
                assert_stderr_contains(&result, "not valid UTF-8");
                assert!(
                    !String::from_utf8_lossy(&result.stdout).contains("Preset Source"),
                    "{result:?}"
                );
                assert!(
                    !String::from_utf8_lossy(&result.stdout).contains("Presets Overlay"),
                    "{result:?}"
                );
                assert_eq!(fs::read(&config).unwrap(), before);
                assert!(!raw.exists());
                assert_eq!(alias.exists(), alias_exists);
                if alias_exists {
                    assert_eq!(fs::read(alias.join("marker")).unwrap(), b"sibling");
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn preset_links_reject_lossy_home_expansion_but_accept_unrelated_absolute_paths() {
    use std::os::unix::ffi::OsStringExt;
    for args in [vec!["preset", "link"], vec!["preset", "overlay", "link"]] {
        for operand in ["~/source", "$HOME/source", "${HOME}/source"] {
            let fixture = Fixture::new();
            let raw_home = fixture
                .0
                .join(std::ffi::OsString::from_vec(b"home-\xff".to_vec()));
            let alias = fixture.0.join("home-\u{fffd}/source");
            fs::create_dir_all(&alias).unwrap();
            fs::write(alias.join("marker"), "sibling").unwrap();
            let state = fixture.0.join("state");
            fs::create_dir_all(&state).unwrap();
            let config = state.join("config.toml");
            let before = b"schema_version = 3\n# preserve this config\n";
            fs::write(&config, before).unwrap();
            let run = |operand: &std::ffi::OsStr| {
                fixture
                    .command()
                    .env("HOME", &raw_home)
                    .env_remove("SUDO_USER")
                    .args(&args)
                    .arg(operand)
                    .output()
                    .unwrap()
            };
            let result = run(std::ffi::OsStr::new(operand));
            assert_eq!(
                result.status.code(),
                Some(1),
                "{args:?} {operand}: {result:?}"
            );
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(fs::read(alias.join("marker")).unwrap(), b"sibling");
            let selected = fixture.0.join("absolute-source");
            fs::create_dir_all(&selected).unwrap();
            let result = run(selected.as_os_str());
            assert_eq!(result.status.code(), Some(0), "{result:?}");
            let saved: toml::Value = toml::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
            let key = if args.len() == 2 {
                "presets_dir"
            } else {
                "presets_overlay_dir"
            };
            assert_eq!(
                saved[key].as_str().unwrap(),
                fs::canonicalize(selected).unwrap().to_str().unwrap()
            );
        }
    }
}

#[test]
fn preset_links_keep_utf8_expansion_create_modes_and_noop_persistence() {
    for (args, key, mode) in [
        (vec!["preset", "link"], "presets_dir", "snapshot"),
        (vec!["preset", "link", "--live"], "presets_dir", "live"),
        (
            vec!["preset", "overlay", "link"],
            "presets_overlay_dir",
            "snapshot",
        ),
    ] {
        let (fixture, state) = Fixture::with_empty_state();
        let config = state.join("config.toml");
        fs::write(
            &config,
            "schema_version = 3\n# preserve comment\n[env]\nKEY = 'unchanged'\n",
        )
        .unwrap();
        let leaf = if cfg!(unix) {
            "source ' spaces\u{a0}\nFORGED=source\r\t\u{1b}\\literal中文"
        } else {
            "source ' spaces\u{a0}"
        };
        let selected = fixture.0.join("home").join(leaf);
        let run = |operand| {
            fixture
                .command()
                .env_remove("SUDO_USER")
                .env("SHINE_LINK_LEAF", leaf)
                .args(&args)
                .arg(operand)
                .arg("--create")
                .output()
                .unwrap()
        };
        let result = run("~/$SHINE_LINK_LEAF");
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert!(selected.is_dir());
        let before = fs::read(&config).unwrap();
        let text = std::str::from_utf8(&before).unwrap();
        assert!(text.contains("# preserve comment"));
        let saved: toml::Value = toml::from_str(text).unwrap();
        assert_eq!(
            saved[key].as_str().unwrap(),
            fs::canonicalize(&selected).unwrap().to_str().unwrap()
        );
        assert_eq!(saved["env"]["KEY"].as_str(), Some("unchanged"));
        assert_eq!(
            saved
                .get("external_shell_mode")
                .and_then(toml::Value::as_str)
                .unwrap_or("snapshot"),
            mode
        );
        let result = run("$HOME/$SHINE_LINK_LEAF");
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_stdout_contains(&result, "already linked");
        assert!(
            !String::from_utf8_lossy(&result.stdout).contains(['\r', '\t', '\u{1b}']),
            "{result:?}"
        );
        assert_eq!(fs::read(&config).unwrap(), before);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn preset_links_reject_existing_non_utf8_sources_and_canonical_symlink_targets() {
    use std::os::unix::{ffi::OsStringExt, fs::symlink};
    for args in [vec!["preset", "link"], vec!["preset", "overlay", "link"]] {
        let fixture = Fixture::new();
        let raw = fixture
            .0
            .join(std::ffi::OsString::from_vec(b"source-\xff".to_vec()));
        fs::create_dir_all(&raw).unwrap();
        fs::write(raw.join("marker"), "original").unwrap();
        let linked = fixture.0.join("utf8-link");
        symlink(&raw, &linked).unwrap();
        let state = fixture.0.join("state");
        fs::create_dir_all(&state).unwrap();
        let config = state.join("config.toml");
        let before = b"schema_version = 3\n# no changes\n";
        fs::write(&config, before).unwrap();
        for operand in [&raw, &linked] {
            let result = fixture
                .command()
                .args(&args)
                .arg(operand)
                .arg("--create")
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1), "{result:?}");
            assert_stderr_contains(&result, "not valid UTF-8");
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(fs::read(raw.join("marker")).unwrap(), b"original");
            assert_eq!(fs::read_link(&linked).unwrap(), raw);
        }
    }
}

#[cfg(unix)]
#[test]
fn preset_source_notes_escape_paths_without_changing_effective_layers_or_state() {
    let fixture = Fixture::new();
    let state = fixture.0.join("base\nFORGED=source\u{1b}");
    fs::create_dir(&state).unwrap();
    let base = state.join("presets");
    let overlay = fixture.0.join("overlay\nFORGED=overlay\u{1b}");
    for (root, description) in [(&base, "from-base"), (&overlay, "from-overlay")] {
        let category = root.join("app/demo");
        fs::create_dir_all(&category).unwrap();
        fs::write(category.join("shine.toml"), format!("metadata_schema_version = 2\ndescription = '{description}'\ndest = '~/.config/demo'\n[[files]]\nsource = 'config.txt'\n")).unwrap();
        fs::write(category.join("config.txt"), description).unwrap();
    }
    for use_overlay in [false, true] {
        let config = if use_overlay {
            format!(
                "schema_version = 3\npresets_overlay_dir = {}\n",
                serde_json::to_string(overlay.to_str().unwrap()).unwrap()
            )
        } else {
            "schema_version = 3\n".to_owned()
        };
        fs::write(state.join("config.toml"), &config).unwrap();
        for args in [
            vec!["app", "list"],
            vec!["app", "info", "demo"],
            vec!["list", "--available", "app"],
        ] {
            let result = fixture
                .command()
                .env_remove("SUDO_USER")
                .env("NO_COLOR", "1")
                .env("SHINE_CONFIG_DIR", &state)
                .args(&args)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(0), "{args:?}: {result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            let text = String::from_utf8(result.stdout).unwrap();
            assert!(text.contains("base\\nFORGED=source\\u{1b}"), "{text:?}");
            assert_eq!(
                text.contains("overlay\\nFORGED=overlay\\u{1b}"),
                use_overlay,
                "{text:?}"
            );
            assert_eq!(text.contains("◈ Presets Overlay"), use_overlay, "{text:?}");
            assert!(!text.contains("◈ Shell Deployment"), "{text:?}");
            assert!(
                text.contains(if use_overlay {
                    "from-overlay"
                } else {
                    "from-base"
                }),
                "{text:?}"
            );
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=")),
                "{text:?}"
            );
            assert_eq!(
                fs::read_to_string(state.join("config.toml")).unwrap(),
                config
            );
            assert!(!state.join("app-manifest.toml").exists());
            assert!(!fixture.0.join("home/.config").exists());
        }
    }
    for (root, expected) in [
        (&base, b"from-base".as_slice()),
        (&overlay, b"from-overlay".as_slice()),
    ] {
        assert_eq!(
            fs::read(root.join("app/demo/config.txt")).unwrap(),
            expected
        );
    }
}

#[test]
fn app_catalog_queries_escape_metadata_without_changing_source_or_install_state() {
    for (name, shown_name) in [
        ("demo", "demo"),
        #[cfg(unix)]
        ("demo界\nFORGED=name\u{1b}", "demo界\\nFORGED=name\\u{1b}"),
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let category = state.join("presets/app").join(name);
        fs::create_dir_all(&category).unwrap();
        let source = if name != shown_name {
            "config\nFORGED=file\u{1b}.txt"
        } else {
            "config.txt"
        };
        let dest = if name != shown_name {
            "~/.config/demo\nFORGED=path\u{1b}"
        } else {
            "~/.config/demo"
        };
        let description = "DESC\nFORGED=installed\u{1b}[31m";
        let file_description = "FILE\rFAKE\tVALUE";
        let metadata = format!(
            "metadata_schema_version = 2\ndescription = {}\ndest = {}\nlist_mode = 'files'\n[[files]]\nsource = {}\ndescription = {}\n[[files]]\nsource = 'other.txt'\n",
            serde_json::to_string(description).unwrap(),
            serde_json::to_string(dest).unwrap(),
            serde_json::to_string(source).unwrap(),
            serde_json::to_string(file_description).unwrap(),
        );
        fs::write(category.join("shine.toml"), &metadata).unwrap();
        fs::write(category.join(source), "demo").unwrap();
        fs::write(category.join("other.txt"), "other").unwrap();
        let sibling = state.join("presets/app/short");
        fs::create_dir(&sibling).unwrap();
        fs::write(sibling.join("shine.toml"), "metadata_schema_version = 2\ndescription = 'sibling'\ndest = '~/.config/short'\n[[files]]\nsource = 'other.txt'\n").unwrap();
        fs::write(sibling.join("other.txt"), "sibling").unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let query = |args: &[&str]| {
            let result = fixture.run_without_sudo_user(args);
            assert_eq!(result.status.code(), Some(0), "{args:?}: {result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            let text = String::from_utf8(result.stdout).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=")),
                "{text:?}"
            );
            text
        };
        let canonical = format!("app/{name}");
        for args in [
            vec!["app", "list"],
            vec!["app", "info", name],
            vec!["info", &canonical],
        ] {
            let text = query(&args);
            assert!(
                text.contains("DESC\\nFORGED=installed\\u{1b}[31m"),
                "{text:?}"
            );
            assert_eq!(
                text.contains("FILE\\rFAKE\\tVALUE"),
                args[1] != "list",
                "{text:?}"
            );
            if name != shown_name && args[1] != "list" {
                assert!(text.contains("config\\nFORGED=file\\u{1b}.txt"), "{text:?}");
                assert!(
                    text.contains("~/.config/demo\\nFORGED=path\\u{1b}"),
                    "{text:?}"
                );
            }
            if args[1] == "list" {
                let width = console::measure_text_width(shown_name).max("short".len());
                assert!(
                    text.contains(&format!(
                        "  {shown_name}{}  DESC",
                        " ".repeat(width - console::measure_text_width(shown_name))
                    )),
                    "{text:?}"
                );
                assert!(
                    text.contains(&format!(
                        "  short{}  sibling",
                        " ".repeat(width - "short".len())
                    )),
                    "{text:?}"
                );
            } else {
                assert!(text.contains(&format!("{shown_name}  DESC")), "{text:?}");
                if name != shown_name {
                    assert!(
                        text.contains(
                            "original target (control characters; copyable command omitted)"
                        ),
                        "{text:?}"
                    );
                    assert!(!text.contains("Run `shine install"), "{text:?}");
                } else {
                    assert!(
                        text.contains("Run `shine install app/demo` to install."),
                        "{text:?}"
                    );
                }
            }
            assert_eq!(
                fs::read_to_string(category.join("shine.toml")).unwrap(),
                metadata
            );
            assert_eq!(fs::read(category.join(source)).unwrap(), b"demo");
            assert_eq!(
                fs::read(state.join("config.toml")).unwrap(),
                b"schema_version = 3\n"
            );
            assert!(!state.join("app-manifest.toml").exists());
            assert!(!fixture.0.join("home/.config").exists());
        }
        let installed = fixture
            .command()
            .env_remove("SUDO_USER")
            .args(["app", "install", name, "--yes"])
            .output()
            .unwrap();
        if name != shown_name {
            assert_eq!(installed.status.code(), Some(1), "{installed:?}");
            assert!(
                String::from_utf8_lossy(&installed.stderr)
                    .contains("operation identity must be non-empty and single-line")
            );
            assert!(!state.join("app-manifest.toml").exists());
            assert!(!fixture.0.join("home/.config").exists());
            continue;
        }
        assert!(installed.status.success(), "{installed:?}");
        let receipt = state.join("app-manifest.toml");
        let before = fs::read(&receipt).unwrap();
        let manifest: shine_core::install::AppManifest =
            toml::from_str(std::str::from_utf8(&before).unwrap()).unwrap();
        assert!(
            manifest
                .find_by_source(&format!("app/{name}/{source}"))
                .is_some()
        );
        let text = query(&["app", "info", name]);
        assert!(
            text.contains("DESC\\nFORGED=installed\\u{1b}[31m"),
            "{text:?}"
        );
        assert!(text.contains("FILE\\rFAKE\\tVALUE"), "{text:?}");
        assert!(text.ends_with("  2 up to date\n"), "{text:?}");
        assert_eq!(fs::read(receipt).unwrap(), before);
        assert_eq!(
            fs::read_to_string(category.join("shine.toml")).unwrap(),
            metadata
        );
    }
}

#[test]
fn shell_catalog_queries_encode_fields_and_keep_comment_paragraphs_and_target_policy() {
    for (name, shown_name) in [
        ("demo", "demo"),
        #[cfg(unix)]
        ("demo\nFORGED=name\u{1b}", "demo\\nFORGED=name\\u{1b}"),
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let category = state.join("presets/shell").join(name);
        fs::create_dir_all(&category).unwrap();
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        let comment = if cfg!(windows) {
            "comment.ps1"
        } else {
            "comment.sh"
        };
        let metadata = format!(
            "description = \"CATEGORY\\nFORGED=category\\u001b\"\n[[files]]\nsource = '{script}'\ntarget = 'tool'\ndescription = \"DESC\\nFORGED=record\\u001b\"\n[files.permissions]\nschema_version = 1\n[[files]]\nsource = '{comment}'\ntarget = 'comment'\n[files.permissions]\nschema_version = 1\n"
        );
        fs::write(category.join("shine.toml"), &metadata).unwrap();
        fs::write(category.join(script), "# fixture; never executed\n").unwrap();
        let comments = "# COMMENT\u{1b}[31m\n#\n# CONTINUED\tliteral\n";
        fs::write(category.join(comment), comments).unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let run = |args: &[&str], code| {
            let result = fixture.run_without_sudo_user(args);
            assert_eq!(result.status.code(), Some(code), "{args:?}: {result:?}");
            if code == 0 {
                assert!(result.stderr.is_empty(), "{result:?}");
            }
            result
        };
        let selected = format!("{name}/tool");
        let canonical = format!("shell/{selected}");
        for args in [
            vec!["shell", "list"],
            vec!["shell", "info", name],
            vec!["shell", "info", &selected],
            vec!["info", &canonical],
        ] {
            let text = String::from_utf8(run(&args, 0).stdout).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=")),
                "{text:?}"
            );
            if args[1] == "list" {
                assert!(
                    text.contains(&format!("  {shown_name}  2 scripts")),
                    "{text:?}"
                );
                assert!(
                    text.contains("comment    COMMENT\\u{1b}[31m\n    tool       DESC\n"),
                    "{text:?}"
                );
                assert!(!text.contains("CONTINUED"), "{text:?}");
                assert!(!text.contains("FORGED=record"), "{text:?}");
            } else {
                assert!(text.contains("DESC\\nFORGED=record\\u{1b}"), "{text:?}");
                let category_query = args.last() == Some(&name);
                if category_query {
                    assert!(
                        text.contains(
                            "       COMMENT\\u{1b}[31m\n       \n       CONTINUED\\tliteral\n"
                        ),
                        "{text:?}"
                    );
                }
                assert!(
                    text.contains(&format!(
                        "{shown_name}  CATEGORY\\nFORGED=category\\u{{1b}}"
                    )),
                    "{text:?}"
                );
                assert_eq!(
                    text.contains(&format!("Source       shell/{shown_name}/{script}")),
                    !category_query,
                    "{text:?}"
                );
                if name != shown_name {
                    assert!(
                        text.contains(
                            "original target (control characters; copyable command omitted)"
                        ),
                        "{text:?}"
                    );
                    assert!(!text.contains("Run `shine"), "{text:?}");
                } else {
                    let target = if category_query { "demo" } else { "demo/tool" };
                    assert!(
                        text.contains(&format!("Run `shine install shell/{target}`")),
                        "{text:?}"
                    );
                }
            }
            assert!(!state.join("shell-manifest.toml").exists());
        }
        let sibling = state.join("presets/shell/other");
        fs::create_dir(&sibling).unwrap();
        fs::write(sibling.join("shine.toml"), format!("[[files]]\nsource = '{script}'\ntarget = 'tool'\n[files.permissions]\nschema_version = 1\n")).unwrap();
        fs::write(sibling.join(script), "# untouched sibling\n").unwrap();
        let ambiguous = run(&["shell", "info", "tool"], 1);
        let error = String::from_utf8(ambiguous.stderr).unwrap();
        assert!(error.contains("ambiguous shell preset target"), "{error:?}");
        assert!(error.contains(&format!("{shown_name}/tool")), "{error:?}");
        assert!(error.contains("other/tool"), "{error:?}");
        assert!(!error.contains('\u{1b}'), "{error:?}");
        assert!(
            !error.lines().any(|line| line.starts_with("FORGED=")),
            "{error:?}"
        );
        for target in [
            "missing\nFORGED=error\u{1b}".to_owned(),
            format!("{name}/missing\nFORGED=error\u{1b}"),
        ] {
            let result = run(&["shell", "info", &target], 1);
            let error = String::from_utf8(result.stderr).unwrap();
            assert!(error.contains("\\nFORGED=error\\u{1b}"), "{error:?}");
            assert!(!error.contains('\u{1b}'), "{error:?}");
            assert!(
                !error.lines().any(|line| line.starts_with("FORGED=")),
                "{error:?}"
            );
        }
        if name == shown_name {
            for command in ["tool", "comment"] {
                run(
                    &["trust", "grant", &format!("shell/demo/{command}"), "--yes"],
                    0,
                );
            }
            run(&["shell", "install", "demo", "--yes"], 0);
            let receipt = state.join("shell-manifest.toml");
            let before = fs::read(&receipt).unwrap();
            let text = String::from_utf8(run(&["shell", "info", "demo/tool"], 0).stdout).unwrap();
            assert!(text.contains("DESC\\nFORGED=record\\u{1b}"), "{text:?}");
            assert!(text.contains("  ✓  tool  [up-to-date]"), "{text:?}");
            assert!(!text.contains("Run `shine"), "{text:?}");
            assert_eq!(fs::read(receipt).unwrap(), before);
        }
        assert_eq!(
            fs::read_to_string(category.join("shine.toml")).unwrap(),
            metadata
        );
        assert_eq!(
            fs::read_to_string(category.join(comment)).unwrap(),
            comments
        );
        assert_eq!(
            fs::read(state.join("config.toml")).unwrap(),
            b"schema_version = 3\n"
        );
    }
}

#[test]
fn installed_info_encodes_metadata_but_preserves_explicit_content_and_receipts() {
    for (kind, file_description) in [("app", true), ("app", false), ("shell", true)] {
        let fixture = Fixture::new();
        #[cfg(unix)]
        let fixture = {
            let root = fixture.0.with_file_name(format!(
                "{}-root\nFORGED=path\u{1b}",
                fixture.0.file_name().unwrap().to_str().unwrap()
            ));
            fs::rename(&fixture.0, &root).unwrap();
            Fixture(root)
        };
        let state = fixture.0.join("state");
        let category = state.join("presets").join(kind).join("demo");
        fs::create_dir_all(&category).unwrap();
        let description = "DESC\nFORGED=record\u{1b}[31m";
        let category_description = "CATEGORY\nFORGED=fallback\u{1b}[31m";
        let label = "LABEL\nFORGED=name\u{1b}";
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        let source = if kind == "app" { "config.txt" } else { script };
        let quoted_description = serde_json::to_string(description).unwrap();
        let metadata = if kind == "app" {
            format!(
                "metadata_schema_version = 2\ndest = '~/.config/demo'\ndescription = {}\n[[files]]\nsource = '{source}'\ndisplay_name = {}\n{}",
                serde_json::to_string(category_description).unwrap(),
                serde_json::to_string(label).unwrap(),
                if file_description {
                    format!("description = {quoted_description}\n")
                } else {
                    String::new()
                }
            )
        } else {
            format!(
                "[[files]]\nsource = '{source}'\ntarget = 'tool'\ndescription = {quoted_description}\n[files.permissions]\nschema_version = 1\n"
            )
        };
        let content = b"# fixture; never executed\n# RAW_CONTENT\t\x1b[32m\n";
        fs::write(category.join("shine.toml"), &metadata).unwrap();
        fs::write(category.join(source), content).unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let run = |args: &[&str]| {
            let result = fixture.run_without_sudo_user(args);
            assert_eq!(result.status.code(), Some(0), "{args:?}: {result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            String::from_utf8(result.stdout).unwrap()
        };
        if kind == "shell" {
            run(&["trust", "grant", "shell/demo/tool", "--yes"]);
        }
        run(&[kind, "install", "demo", "--yes"]);
        let receipt = state.join(format!("{kind}-manifest.toml"));
        let before = fs::read(&receipt).unwrap();
        let target = if kind == "app" {
            "app/demo"
        } else {
            "shell/demo/tool"
        };
        for option in [None, Some("--diff"), Some("--verbose")] {
            let mut args = vec!["info", target];
            args.extend(option);
            let text = run(&args);
            // Source notes have a separate renderer; inspect the installed-info section.
            let heading = if kind == "app" {
                "App Config:"
            } else {
                "Shell Preset:"
            };
            let report = &text[text.find(heading).unwrap()..];
            let (metadata_text, body) = if option == Some("--verbose") {
                report.split_once("--- Content:").unwrap()
            } else {
                (report, "")
            };
            let expected = if kind == "app" && !file_description {
                "Description  CATEGORY\\nFORGED=fallback\\u{1b}[31m"
            } else {
                "Description  DESC\\nFORGED=record\\u{1b}[31m"
            };
            assert!(metadata_text.contains(expected), "{text:?}");
            if kind == "app" {
                assert!(
                    metadata_text.contains("App Config: LABEL\\nFORGED=name\\u{1b}"),
                    "{text:?}"
                );
            } else {
                assert!(
                    metadata_text.contains("Shell Preset: demo/tool"),
                    "{text:?}"
                );
            }
            assert!(!metadata_text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !metadata_text
                    .lines()
                    .any(|line| line.starts_with("FORGED=")),
                "{text:?}"
            );
            if cfg!(unix) {
                assert!(
                    metadata_text.contains("-root\\nFORGED=path\\u{1b}"),
                    "{text:?}"
                );
                assert!(!body.contains("-root\nFORGED=path\u{1b}"), "{text:?}");
            }
            if option == Some("--verbose") {
                assert!(
                    body.ends_with(std::str::from_utf8(content).unwrap()),
                    "{text:?}"
                );
            }
            assert_eq!(fs::read(&receipt).unwrap(), before);
            assert_eq!(fs::read(category.join(source)).unwrap(), content);
            assert_eq!(
                fs::read_to_string(category.join("shine.toml")).unwrap(),
                metadata
            );
        }
    }
}

#[test]
fn app_targets_preserve_whitespace_identity_across_lifecycle_and_info() {
    for selected in [
        " demo",
        "demo\u{a0}",
        #[cfg(unix)]
        "demo ",
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        for (category, dest) in [("demo", "base"), (selected, "selected")] {
            let preset = state.join("presets/app").join(category);
            fs::create_dir_all(&preset).unwrap();
            fs::write(preset.join("shine.toml"), format!("metadata_schema_version = 2\ndescription = '{dest} description'\ndest = '~/.config/{dest}'\n[[files]]\nsource = 'config.txt'\n")).unwrap();
            fs::write(preset.join("config.txt"), "v1").unwrap();
        }
        // A real whitespace-only category must not bypass the blank-operand guard
        // through available-info fallback. NBSP is a valid filename on Windows.
        let blank = state.join("presets/app/\u{a0}");
        fs::create_dir_all(&blank).unwrap();
        fs::write(blank.join("shine.toml"), "metadata_schema_version = 2\ndest = '~/.config/blank'\n[[files]]\nsource = 'config.txt'\n").unwrap();
        fs::write(blank.join("config.txt"), "blank").unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let canonical = format!("app/{selected}");
        let check_info = || {
            fixture.run_expect_code(&["info", "\u{a0}"], 1);
            for target in [selected, canonical.as_str()] {
                let result = fixture.run_expect_code(&["info", target], 0);
                let text = String::from_utf8(result.stdout).unwrap();
                assert!(text.contains("selected description"), "{text}");
                assert!(!text.contains("base description"), "{text}");
            }
        };
        check_info(); // Available fallback, before any receipts exist.
        for category in ["demo", selected] {
            fixture.run_expect_code(&["app", "install", category, "--yes"], 0);
        }
        check_info(); // Installed target and alias lookup.
        let base = fixture.0.join("home/.config/base/config.txt");
        let destination = fixture.0.join("home/.config/selected/config.txt");
        let source = state.join("presets/app").join(selected).join("config.txt");
        let receipt = state.join("app-manifest.toml");
        let manifest: shine_core::install::AppManifest =
            toml::from_str(&fs::read_to_string(&receipt).unwrap()).unwrap();
        let sibling = manifest
            .entries
            .iter()
            .find(|entry| entry.destination == base)
            .unwrap()
            .clone();
        fs::write(&source, "v2").unwrap();
        fixture.run_expect_code(&["install", selected, "--yes"], 0);
        assert_eq!(fs::read(&destination).unwrap(), b"v2");
        assert_eq!(fs::read(&base).unwrap(), b"v1");
        fs::write(&source, "v3").unwrap();
        let before = fs::read(&receipt).unwrap();
        let denied = fixture.run_expect_code(&["upgrade", &canonical], 1);
        assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert_eq!(fs::read(&destination).unwrap(), b"v2");
        fixture.run_expect_code(&["upgrade", &canonical, "--yes"], 0);
        assert_eq!(fs::read(&destination).unwrap(), b"v3");
        fs::write(&source, "v4").unwrap();
        let before = fs::read(&receipt).unwrap();
        for args in [
            vec!["update", canonical.as_str()],
            vec!["uninstall", canonical.as_str(), "--dry-run"],
        ] {
            let result = fixture.run_expect_code(&args, 0);
            let text = String::from_utf8(result.stdout).unwrap().replace('\\', "/");
            if args[0] == "update" {
                assert!(text.contains("update available"), "{text}");
            } else {
                assert!(text.contains("/selected/config.txt"), "{text}");
                assert!(!text.contains("/base/config.txt"), "{text}");
            }
            assert_eq!(fs::read(&receipt).unwrap(), before);
            assert_eq!(fs::read(&destination).unwrap(), b"v3");
            assert_eq!(fs::read(&base).unwrap(), b"v1");
        }
        fixture.run_expect_code(&["uninstall", selected, "--yes"], 0);
        assert!(!destination.exists());
        assert_eq!(fs::read(&base).unwrap(), b"v1");
        let manifest: shine_core::install::AppManifest =
            toml::from_str(&fs::read_to_string(&receipt).unwrap()).unwrap();
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0], sibling);
    }
}

#[test]
fn shell_targets_preserve_whitespace_identity_across_lifecycle_and_info() {
    for selected in [
        " demo",
        "demo\u{a0}",
        #[cfg(unix)]
        "demo ",
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        for (category, command) in [("demo", "base-tool"), (selected, "selected-tool")] {
            let preset = state.join("presets/shell").join(category);
            fs::create_dir_all(&preset).unwrap();
            fs::write(preset.join("shine.toml"), format!("[[files]]\nsource = '{script}'\ntarget = '{command}'\n[files.permissions]\nschema_version = 1\n")).unwrap();
            fs::write(preset.join(script), "# fixture; never executed\n").unwrap();
        }
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let canonical = format!("shell/{selected}");
        for args in [
            vec!["shell", "info", selected],
            vec!["info", canonical.as_str()],
        ] {
            let result = fixture.run_expect_code(&args, 0);
            let text = String::from_utf8(result.stdout).unwrap();
            assert!(text.contains("selected-tool"), "{text}");
            assert!(!text.contains("base-tool"), "{text}");
        }
        for (category, command) in [("demo", "base-tool"), (selected, "selected-tool")] {
            fixture.run_expect_code(
                &[
                    "trust",
                    "grant",
                    &format!("shell/{category}/{command}"),
                    "--yes",
                ],
                0,
            );
            fixture.run_expect_code(&["shell", "install", category, "--yes"], 0);
        }
        let receipt = state.join("shell-manifest.toml");
        let manifest: shine_core::runtime::ShellManifest =
            toml::from_str(&fs::read_to_string(&receipt).unwrap()).unwrap();
        let sibling = manifest
            .entries
            .iter()
            .find(|entry| entry.category == "demo")
            .unwrap()
            .clone();
        assert!(
            manifest
                .entries
                .iter()
                .any(|entry| entry.category == selected)
        );
        let launcher = |command| {
            shine_core::runtime::command_path_for_name(
                &state.join("bin"),
                std::ffi::OsStr::new(command),
            )
        };
        let base_launcher = launcher("base-tool");
        let selected_launcher = launcher("selected-tool");
        let base_bytes = fs::read(&base_launcher).unwrap();
        let selected_bytes = fs::read(&selected_launcher).unwrap();
        let before = fs::read(&receipt).unwrap();
        let preview = fixture.run_expect_code(&["shell", "uninstall", selected, "--dry-run"], 0);
        let text = String::from_utf8(preview.stdout).unwrap();
        // Shell preview is an aggregate; target isolation is checked on the
        // launchers and receipts below, rather than assuming per-command rows.
        let removals = if cfg!(windows) { 2 } else { 1 };
        assert!(text.contains(&format!("{removals} would remove")), "{text}");
        let denied = fixture.run_expect_code(&["shell", "uninstall", selected], 1);
        assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert_eq!(fs::read(&selected_launcher).unwrap(), selected_bytes);
        assert_eq!(fs::read(&base_launcher).unwrap(), base_bytes);
        fixture.run_expect_code(&["shell", "uninstall", selected, "--yes"], 0);
        assert!(!selected_launcher.exists());
        assert_eq!(fs::read(&base_launcher).unwrap(), base_bytes);
        let manifest: shine_core::runtime::ShellManifest =
            toml::from_str(&fs::read_to_string(&receipt).unwrap()).unwrap();
        assert_eq!(manifest.entries, vec![sibling]);
    }
}

#[tokio::test]
async fn preset_trust_requires_complete_current_os_requirements_before_granting() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let presets = state.join("presets");
    let shell = presets.join("shell/demo");
    fs::create_dir_all(&shell).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let ext = if cfg!(windows) { "ps1" } else { "sh" };
    let mut metadata = String::from("metadata_schema_version=2\n");
    for name in ["tool", "kept"] {
        metadata.push_str(&format!(
            "[[files]]\nsource='{name}.{ext}'\ntarget='{name}'\n"
        ));
        fs::write(shell.join(format!("{name}.{ext}")), "# fixture\n").unwrap();
    }
    fs::write(shell.join("shine.toml"), metadata).unwrap();

    let os = cli::sys::detect_os_id().await.unwrap();
    let sys = presets.join("sys").join(&os);
    let manifest = sys.join("shine.toml");
    let profile_target = format!("sys/profile/{os}");
    let inspect = ["trust", "inspect", "preset"];
    let inspect_ok = || String::from_utf8(fixture.run_expect_code(&inspect, 0).stdout).unwrap();
    let missing = inspect_ok();
    assert!(
        missing.contains("shell/demo/tool") && !missing.contains(&profile_target),
        "{missing}"
    );

    fs::create_dir_all(sys.join("profile")).unwrap();
    fs::write(sys.join(format!("profile/base.pre.{ext}")), "# fixture\n").unwrap();
    fs::write(&manifest, "version=2\nitems=[]\n").unwrap();
    assert!(!inspect_ok().contains(&profile_target));
    fs::write(
        sys.join(format!("profile/base.pre.{ext}")),
        "echo fixture\n",
    )
    .unwrap();
    let valid = inspect_ok();
    assert!(
        valid.contains("shell/demo/tool") && valid.contains(&profile_target),
        "{valid}"
    );

    fs::write(&manifest, "version=2\nitems=[\n").unwrap();
    let assert_manifest_error = |args: &[&str], cause: &str| {
        let failure = fixture.run_expect_code(args, 1);
        let error = String::from_utf8(failure.stderr).unwrap();
        assert!(error.contains(&format!("sys/{os}/shine.toml")), "{error}");
        assert!(error.contains(cause), "{error}");
    };
    let grant = ["trust", "grant", "preset", "--yes"];
    let store = state.join("trust.toml");
    assert_manifest_error(&inspect, "unclosed array");
    assert_manifest_error(&grant, "unclosed array");
    assert!(!store.exists());

    fixture.run_expect_code(&["trust", "grant", "shell/demo/kept", "--yes"], 0);
    let before = fs::read_to_string(&store).unwrap();
    let saved: shine_core::trust::TrustStoreV1 = toml::from_str(&before).unwrap();
    assert_eq!(saved.grants.len(), 1);
    assert_eq!(saved.grants[0].target, "shell/demo/kept");
    assert_manifest_error(&grant, "unclosed array");
    assert_eq!(fs::read_to_string(&store).unwrap(), before);

    fs::write(&manifest, b"version=2\n#\xff\n").unwrap();
    assert_manifest_error(&inspect, "must be UTF-8");
    assert_manifest_error(&grant, "must be UTF-8");
    assert_eq!(fs::read_to_string(store).unwrap(), before);
}

#[test]
fn trust_list_is_read_only_even_under_a_broken_project() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("shine.config.toml")).unwrap();
    let output = f.run_expect_code(&["trust", "list"], 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("No external-code trust grants"));
    assert!(!f.0.join("state").exists());
}

#[test]
fn trust_list_and_revoke_escape_display_without_changing_stored_target_identity() {
    use shine_core::plan::{PermissionSetV1, SnapshotDigestV1};
    use shine_core::trust::{
        TrustCapabilityV1, TrustGrantV1, TrustRequirementV1, TrustSourceV1, TrustStoreV1,
    };
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    fs::create_dir_all(state.join("presets")).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    fs::write(state.join("shine.env.toml"), "INVALID = [").unwrap();
    fs::write(fixture.0.join("shine.config.toml"), "[broken").unwrap();
    let target = "app/demo\x1b[31m\nFORGED";
    let requirement = TrustRequirementV1 {
        target: target.into(),
        capability: TrustCapabilityV1::AppHook,
        code_digest: SnapshotDigestV1::builder("code").finish(),
        permissions_declared: true,
        permissions: PermissionSetV1::default(),
        development_source: Some(TrustSourceV1 {
            identity: SnapshotDigestV1::builder("source").finish(),
            labels: vec!["external:/source\x1b[0m\nFORGED".into()],
        }),
    };
    let mut sibling = requirement.clone();
    sibling.target = "app/sibling".into();
    let store = TrustStoreV1 {
        grants: vec![
            TrustGrantV1::for_development_requirement(&requirement).unwrap(),
            TrustGrantV1::for_reviewed_requirement(&sibling),
        ],
        ..Default::default()
    };
    let path = state.join("trust.toml");
    fs::write(&path, toml::to_string_pretty(&store).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let before = fs::read(&path).unwrap();
    let run = |args: &[&str], code| {
        let result = fixture.run_expect_code(args, code);
        if code == 0 {
            assert!(result.stderr.is_empty(), "{result:?}");
        } else {
            assert_stderr_contains(&result, "trust target must be");
        }
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(
            !text.lines().any(|line| line.starts_with("FORGED")),
            "{text:?}"
        );
        text
    };
    for args in [vec!["trust", "list"], vec!["trust", "list", "--verbose"]] {
        let text = run(&args, 0);
        assert!(text.contains("app/demo\\u{1b}[31m\\nFORGED"), "{text:?}");
        if args.len() == 3 {
            assert!(
                text.contains("external:/source\\u{1b}[0m\\nFORGED"),
                "{text:?}"
            );
            assert!(
                text.contains("original target (control characters; copyable command omitted)"),
                "{text:?}"
            );
        } else {
            let target_row = text
                .lines()
                .find(|line| line.starts_with("app/demo\\u"))
                .unwrap();
            let sibling_row = text
                .lines()
                .find(|line| line.starts_with("app/sibling"))
                .unwrap();
            assert_eq!(
                target_row.find("development"),
                sibling_row.find("snapshot"),
                "{text}"
            );
        }
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    run(&["trust", "revoke", "app/demo\\u{1b}[31m\\nFORGED"], 1);
    assert_eq!(fs::read(&path).unwrap(), before);
    let revoked = run(&["trust", "revoke", target], 0);
    assert!(
        revoked.contains("Revoked external-code trust for app/demo\\u{1b}[31m\\nFORGED."),
        "{revoked:?}"
    );
    let remaining: TrustStoreV1 = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(remaining.grants.len(), 1);
    assert_eq!(remaining.grants[0].target, "app/sibling");
    let after = fs::read(&path).unwrap();
    let absent = run(&["trust", "revoke", target], 0);
    assert!(
        absent.contains("No external-code trust grants matched app/demo\\u{1b}[31m\\nFORGED."),
        "{absent:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), after);
}

#[cfg(unix)]
#[test]
fn trust_enrollment_escapes_review_and_preserves_consent_and_modes() {
    use shine_core::trust::{TrustModeV1, TrustStoreV1};
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let target = "app/demo\x1b[31m\nFORGED";
    let category = state.join("presets").join(target);
    fs::create_dir_all(&category).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let metadata = "metadata_schema_version = 2\ndest = '~/.config/demo'\npost_install = { command = 'never-executed', args = [] }\n[[files]]\nsource = 'config.txt'\n";
    fs::write(category.join("shine.toml"), metadata).unwrap();
    fs::write(category.join("config.txt"), "preserve").unwrap();
    let path = state.join("trust.toml");
    let run = |args: &[&str], code| {
        let result = fixture.run_expect_code(args, code);
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(
            !text.lines().any(|line| line.starts_with("FORGED")),
            "{text:?}"
        );
        (text, result.stderr)
    };
    assert!(run(&["trust", "inspect", target], 0).1.is_empty());
    assert!(!path.exists());
    let denied = run(&["trust", "grant", target], 1);
    assert!(
        String::from_utf8(denied.1)
            .unwrap()
            .contains("requires an interactive terminal or explicit --yes")
    );
    assert!(!path.exists());
    for development in [false, true] {
        let mut args = vec!["trust", "grant", target, "--yes"];
        if development {
            args.push("--development");
        }
        let (granted, stderr) = run(&args, 0);
        assert!(stderr.is_empty());
        assert!(
            granted.contains("app/demo\\u{1b}[31m\\nFORGED"),
            "{granted:?}"
        );
        let store: TrustStoreV1 = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(store.grants.len(), 1);
        let grant = &store.grants[0];
        assert_eq!(grant.target, target);
        assert_eq!(
            grant.mode,
            if development {
                TrustModeV1::Development
            } else {
                TrustModeV1::Snapshot
            }
        );
        let before = fs::read(&path).unwrap();
        let (inspected, stderr) = run(&["trust", "inspect", target], 0);
        assert!(stderr.is_empty());
        assert!(inspected.contains(&grant.code_digest.as_hex()));
        assert!(
            inspected.contains(if development {
                "development trusted"
            } else {
                "trusted [trusted]"
            }),
            "{inspected:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(
        fs::read_to_string(category.join("shine.toml")).unwrap(),
        metadata
    );
    assert_eq!(fs::read(category.join("config.txt")).unwrap(), b"preserve");
    assert!(!fixture.0.join("home/.config/demo/config.txt").exists());
}

#[test]
fn authoring_missing_control_path_preserves_json_and_failure_exits() {
    let fixture = Fixture::new();
    let path = fixture.0.join("missing\x1b[31m\nFORGED");
    for name in ["validate", "plan", "lint"] {
        for format in ["text", "json"] {
            let mut command = fixture.command();
            command
                .env("NO_COLOR", "1")
                .args(["preset", name])
                .arg(&path);
            command.args(["--format", format]);
            if name == "plan" {
                command.args(["--platform", "windows"]);
            }
            let result = command.output().unwrap();
            assert_eq!(result.status.code(), Some(1), "{name}: {result:?}");
            assert!(result.stderr.is_empty(), "{name}: {result:?}");
            let text = String::from_utf8(result.stdout).unwrap();
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["valid"], false);
                if name == "validate" {
                    assert_eq!(report["path"], path.to_str().unwrap());
                    assert_eq!(report["diagnostics"][0]["code"], "invalid_input");
                }
            } else {
                assert!(!text.contains('\x1b'), "{name}: {text:?}");
                assert!(!text.lines().any(|line| line == "FORGED"), "{text:?}");
                if name == "lint" {
                    assert!(
                        text.contains(
                            "original PATH (control characters; copyable command omitted)"
                        ),
                        "{text:?}"
                    );
                    assert!(!text.contains("`shine preset validate"), "{text:?}");
                }
            }
        }
    }
    assert!(!fixture.0.join("state").exists());
}

#[cfg(unix)]
#[test]
fn authoring_text_escapes_identifiers_without_changing_json_or_warning_policy() {
    let fixture = Fixture::new();
    let name = "demo\x1b[31m\nFORGED";
    let resource = "config\tfile.txt";
    let category = fixture.0.join("app").join(name);
    fs::create_dir_all(&category).unwrap();
    let metadata = "dest = \"~/.config/de\\u001b[31m\\nFORGED\"\n[permissions]\nschema_version = 1\n[[files]]\nsource = \"config\\tfile.txt\"\n";
    fs::write(category.join("shine.toml"), metadata).unwrap();
    fs::write(category.join(resource), "preserve").unwrap();
    for command_name in ["validate", "plan", "lint"] {
        for format in ["text", "json"] {
            let mut command = fixture.command();
            command
                .env("NO_COLOR", "1")
                .args(["preset", command_name])
                .arg(&category);
            command.args(["--format", format]);
            if command_name == "plan" {
                command.args(["--platform", "linux"]);
            }
            let result = command.output().unwrap();
            assert_eq!(result.status.code(), Some(0), "{command_name}: {result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            let text = String::from_utf8(result.stdout).unwrap();
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["valid"], true);
                match command_name {
                    "validate" => assert_eq!(report["categories"][0]["name"], name),
                    "plan" => {
                        assert_eq!(report["target"], format!("app/{name}"));
                        assert_eq!(report["plans"][0]["steps"][0]["resource"], resource);
                    }
                    _ => assert_eq!(report["diagnostics"][0]["target"], format!("app/{name}")),
                }
            } else {
                assert!(!text.contains('\x1b'), "{text:?}");
                assert!(!text.contains('\t'), "{text:?}");
                assert!(
                    !text.lines().any(|line| line.starts_with("FORGED")),
                    "{text:?}"
                );
                assert!(text.contains("demo\\u{1b}[31m\\nFORGED"), "{text:?}");
                if command_name != "validate" {
                    assert!(text.contains("config\\tfile.txt"), "{text:?}");
                }
            }
        }
    }
    let denied = fixture
        .command()
        .args(["preset", "lint"])
        .arg(&category)
        .arg("--deny-warnings")
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(1), "{denied:?}");
    assert_eq!(
        fs::read_to_string(category.join("shine.toml")).unwrap(),
        metadata
    );
    assert_eq!(fs::read(category.join(resource)).unwrap(), b"preserve");
    assert!(!fixture.0.join("state").exists());
}

fn app_discovery_fixture() -> Fixture {
    let fixture = Fixture::new();
    let category = fixture.0.join("state/presets/app/demo");
    fs::create_dir_all(category.join("templates")).unwrap();
    fs::write(category.join("config.toml"), "enabled=true\n").unwrap();
    fs::write(
        category.join("shine.test.toml"),
        "schema_version=1\n[[cases]]\nname='preview'\nplatform='linux'\n",
    )
    .unwrap();
    fs::write(category.join("templates/shine.test.toml"), "example=true\n").unwrap();
    fixture
}

fn assert_app_discovery_targets(fixture: &Fixture, root: &str) {
    let output = fixture.run_expect_code(&["app", "install", "demo", "--dry-run"], 0);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut targets: Vec<_> = stdout
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("[dry-run]"))
        .filter_map(|row| row.split_once('→').map(|(_, target)| target.trim()))
        .collect();
    targets.sort_unstable();
    assert_eq!(
        targets,
        [
            format!("{root}/config.toml"),
            format!("{root}/templates/shine.test.toml")
        ],
        "{stdout}"
    );
}

#[test]
fn app_discovery_with_manifest_excludes_only_root_author_fixture() {
    let fixture = app_discovery_fixture();
    fs::write(
        fixture.0.join("state/presets/app/demo/shine.toml"),
        "metadata_schema_version=2\ndest='~/demo-settings'\n",
    )
    .unwrap();
    assert_app_discovery_targets(&fixture, "~/demo-settings");
    fixture.run_expect_code(&["preset", "test", "state/presets/app/demo"], 0);
}

#[test]
fn app_discovery_without_manifest_excludes_only_root_author_fixture() {
    let fixture = app_discovery_fixture();
    assert_app_discovery_targets(&fixture, "~/.config/demo");
}

fn check_missing_app_script(declaration: &str, field: &str, missing: &str, existing: &[&str]) {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(category.join("scripts")).unwrap();
    fs::write(category.join("config.txt"), "demo").unwrap();
    fs::write(
        category.join("shine.toml"),
        format!("metadata_schema_version=2\ndest='~/.demo'\n{declaration}\n[[files]]\nsource='config.txt'\n"),
    ).unwrap();
    for path in existing {
        fs::write(category.join(path), "").unwrap();
    }
    assert_missing_script_blocks_release(&fixture, field, missing);
}

fn assert_missing_script_blocks_release(fixture: &Fixture, field: &str, missing: &str) {
    let validate = ["preset", "validate", "app/demo", "--format", "json"];
    let pack = ["preset", "pack", "app/demo", "--output", "demo.tar.gz"];
    let archive = fixture.0.join("demo.tar.gz");

    let output = fixture.run_expect_code(&validate, 1);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let diagnostic = &report["categories"][0]["diagnostics"][0];
    assert_eq!(diagnostic["code"], "missing_reference", "{report}");
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains(field) && message.contains(missing),
        "{message}"
    );
    fixture.run_expect_code(&pack, 1);
    assert!(!archive.exists());

    fs::write(fixture.0.join("app/demo").join(missing), "").unwrap();
    fixture.run_expect_code(&validate, 0);
    fixture.run_expect_code(&pack, 0);
    assert!(archive.is_file());
}

#[test]
fn manifest_only_app_requires_its_artifact_before_packaging() {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    fs::write(
        category.join("shine.toml"),
        "dest='~/.demo'\n[artifact]\nscript='build.sh'\n",
    )
    .unwrap();
    assert_missing_script_blocks_release(&fixture, "artifact.script", "build.sh");
}

#[test]
fn preset_validate_and_pack_require_native_hook_script() {
    for field in ["post_install", "post_upgrade"] {
        let script = "scripts/hook.sh";
        let declaration =
            format!("{field}=[{{command='external-tool'}},{{script='{script}',runtime='native'}}]");
        check_missing_app_script(&declaration, &format!("{field}.script"), script, &[]);
    }
}

#[test]
fn preset_validate_and_pack_require_native_artifact_script() {
    check_missing_app_script(
        "[artifact]\nscript='scripts/build.sh'\nruntime='native'",
        "artifact.script",
        "scripts/build.sh",
        &[],
    );
}

#[test]
fn preset_validate_and_pack_require_declared_bun_artifact_teardown() {
    check_missing_app_script(
        "[artifact]\nscript='scripts/build.ts'\nteardown='scripts/remove.ts'\nruntime='bun'",
        "artifact.teardown",
        "scripts/remove.ts",
        &["scripts/build.ts"],
    );
}

fn pack_fixture_with_app_source(source: &str) -> Fixture {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    fs::write(
        category.join("shine.toml"),
        format!("dest='~/.demo'\n[[files]]\nsource='{source}'\n",),
    )
    .unwrap();
    fs::write(category.join("config.toml"), "enabled = true\n").unwrap();
    fs::write(
        category.join("shine.test.toml"),
        "schema_version=1\n[[cases]]\nname='preview'\nplatform='linux'\n",
    )
    .unwrap();
    fixture
}

#[test]
fn inactive_mirror_rejects_early_scaffolds_without_loading_configuration() {
    let mut escaped = Vec::new();
    for args in [
        &["init", "--yes"][..],
        &["preset", "new", "app"],
        &["preset", "new", "sys", "--force"],
        &["preset", "new", "shell"],
        &["preset", "copy", "shell/proxy", "--force"],
    ] {
        let f = Fixture::new();
        let state = f.0.join("selected");
        let project = state.join("overlay/sub");
        fs::create_dir_all(&project).unwrap();
        fs::write(state.join("config.toml"), "bad=[").unwrap();
        let before = upgrade_tree_state(&state);
        let output = f
            .command()
            .current_dir(&project)
            .arg("--config-dir")
            .arg(&state)
            .args(args)
            .output()
            .unwrap();
        if output.status.success()
            || upgrade_tree_state(&state) != before
            || !String::from_utf8_lossy(&output.stderr).contains("read-only")
        {
            escaped.push((args, output));
        }
        assert!(!f.0.join("state").exists());
    }
    assert!(escaped.is_empty(), "{escaped:?}");
}

fn pack_demo_to(f: &Fixture, path: &str) {
    f.run_expect_code(&["preset", "pack", "app/demo", "--output", path], 0);
}

fn assert_pack_preserves_lock(f: &Fixture, declared: &str, physical: &str, relative: &str) {
    let path = f.0.join(physical).join(relative);
    let held = fs::File::create_new(&path).unwrap();
    held.try_lock().unwrap();
    for parent in [declared, physical] {
        let target = format!("{parent}/{relative}");
        let out = f
            .run_without_sudo_user(&["preset", "pack", "app/demo", "--output", &target, "--force"]);
        let probe = fs::File::options()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        assert!(
            matches!(probe.try_lock(), Err(fs::TryLockError::WouldBlock)),
            "{target} replaced the held lock"
        );
        assert!(!out.status.success(), "{out:?}");
    }
    drop(held);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .try_lock()
        .unwrap();
}

#[test]
fn f16_review_maintenance_alias_keeps_the_held_lock_identity() {
    let f = pack_fixture_with_app_source("config.toml");
    let state = f.0.join("state");
    let physical = f.0.join("outside");
    let scope = "a".repeat(64);
    fs::create_dir(&state).unwrap();
    fs::create_dir_all(physical.join(&scope)).unwrap();
    mirror_directory_link(&physical, &state.join("maintenance"));
    for name in ["state.lock", "worker.lock"] {
        assert_pack_preserves_lock(
            &f,
            "state/maintenance",
            "outside",
            &format!("{scope}/{name}"),
        );
    }
    pack_demo_to(&f, "outside/custom.lock");
}

#[test]
fn f16_account_lock_survives_force_pack_through_its_physical_parent() {
    let f = pack_fixture_with_app_source("config.toml");
    let account = f.0.join("account-state");
    fs::create_dir(&account).unwrap();
    mirror_directory_link(&account, &f.0.join("home/.shine"));
    assert_pack_preserves_lock(&f, "home/.shine", "account-state", "sys-profile.lock");
    pack_demo_to(&f, "other/sys-profile.lock");
    assert!(f.0.join("other/sys-profile.lock").is_file());
}

#[test]
fn f16_account_missing_directories_cannot_be_claimed_as_files() {
    let f = pack_fixture_with_app_source("config.toml");
    for path in ["home/.shine/profile", "home/.shine"] {
        let out = f.run_without_sudo_user(&["preset", "pack", "app/demo", "--output", path]);
        assert!(!out.status.success(), "{path} claimed as a file");
        assert!(!f.0.join("home/.shine").exists());
    }
}

#[test]
fn f16_account_directory_links_cannot_be_replaced_by_force_pack() {
    let f = pack_fixture_with_app_source("config.toml");
    let account = f.0.join("account-state");
    let profile = f.0.join("profile-store");
    fs::create_dir(&account).unwrap();
    fs::create_dir(&profile).unwrap();
    mirror_directory_link(&account, &f.0.join("home/.shine"));
    mirror_directory_link(&profile, &account.join("profile"));
    let owner = "ubuntu-sys.owner.json";
    fs::write(profile.join(owner), b"keep").unwrap();
    for path in [
        "home/.shine/profile",
        "account-state/profile",
        "home/.shine",
    ] {
        let out =
            f.run_without_sudo_user(&["preset", "pack", "app/demo", "--output", path, "--force"]);
        assert!(!out.status.success(), "{path} link replaced");
        assert_eq!(
            fs::read(f.0.join("home/.shine/profile").join(owner)).unwrap(),
            b"keep"
        );
    }
    pack_demo_to(&f, "home/.shine/profile/custom.json");
    assert!(profile.join("custom.json").is_file());
}

#[test]
fn f16_review_account_profile_owners_are_reserved_across_runtimes() {
    let f = pack_fixture_with_app_source("config.toml");
    let home = f.0.join("home/.shine");
    let profile = f.0.join("profile-store");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&profile).unwrap();
    mirror_directory_link(&profile, &home.join("profile"));
    for os in ["macos", "macos-login", "ubuntu", "arch", "windows"] {
        let name = format!("{os}-sys.owner.json");
        let path = profile.join(&name);
        for existing in [false, true] {
            if existing {
                fs::write(&path, b"owner").unwrap();
            }
            for (mut command, parent) in [
                (f.command(), "home/.shine/profile"),
                (f.implicit_home(), "profile-store"),
                (f.command(), "profile-store"),
            ] {
                let target = format!("{parent}/{name}");
                let out = command
                    .env_remove("SUDO_USER")
                    .args(["preset", "pack", "app/demo", "--output", &target, "--force"])
                    .output()
                    .unwrap();
                assert!(!out.status.success(), "{target} was writable");
                assert_eq!(fs::read(&path).ok(), existing.then(|| b"owner".to_vec()));
            }
        }
        pack_demo_to(&f, &name);
    }
    pack_demo_to(&f, "profile-store/custom.json");
}

#[test]
fn f16_pack_checks_resolved_control_paths_without_loading_settings() {
    let f = pack_fixture_with_app_source("config.toml");
    let state = f.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "bad=[").unwrap();
    mirror_directory_link(&state, &f.0.join("alias"));
    let before = upgrade_tree_state(&state);
    for target in [
        "alias/missing/../config-write.lock",
        "state/config-write.lock/../other",
        "alias/trust.lock",
        "alias/maintenance/test/state.lock",
        ".shine.config.toml.shine.lock",
        "project/.shine.env.toml.shine.lock",
        ".shine-seal.lock",
        "shine-admin.lockfile",
        ".shine/sys-profile.lock",
        &format!("shine-file-group-locks-123/{}", "a".repeat(64)),
        #[cfg(any(windows, target_os = "macos"))]
        "alias/CONFIG-WRITE.LOCK",
        #[cfg(windows)]
        "alias/config-write.lock.",
        #[cfg(windows)]
        "alias/config-write.lock:stream",
    ] {
        let out = f.run_expect_code(
            &[
                "preset", "pack", "app/demo", "--output", target, "--force", "--format", "json",
            ],
            1,
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["diagnostics"][0], "output_write_failed");
        assert_eq!(upgrade_tree_state(&state), before);
    }
    for target in ["alias/custom.lock", "config-write.lock"] {
        pack_demo_to(&f, target);
        assert!(f.0.join(target).is_file());
    }
}

#[test]
fn inactive_mirror_rejects_pack_destinations_and_allows_reading_sources() {
    let f = pack_fixture_with_app_source("config.toml");
    let state = f.0.join("state");
    fs::create_dir_all(state.join("overlay")).unwrap();
    fs::write(state.join("config.toml"), "bad=[").unwrap();
    fs::rename(f.0.join("app"), state.join("overlay/app")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(state.join("overlay"), f.0.join("alias")).unwrap();
    let before = upgrade_tree_state(&state);
    for output in [
        "state/overlay/missing/demo.tar.gz",
        "state/.shine-overlay-clone-pending/demo.tar.gz",
        #[cfg(unix)]
        "alias/app/../missing/demo.tar.gz",
    ] {
        let out = f.run_expect_code(
            &[
                "preset",
                "pack",
                "state/overlay/app/demo",
                "--output",
                output,
                "--force",
                "--format",
                "json",
            ],
            1,
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["diagnostics"][0], "managed_overlay_read_only");
        assert_eq!(upgrade_tree_state(&state), before);
    }
    f.run_expect_code(
        &[
            "preset",
            "pack",
            "state/overlay/app/demo",
            "--output",
            "demo.tar.gz",
        ],
        0,
    );
    assert!(f.0.join("demo.tar.gz").is_file());
    assert_eq!(upgrade_tree_state(&state), before);
    #[cfg(unix)]
    {
        fs::rename(state.join("overlay"), f.0.join("source")).unwrap();
        std::os::unix::fs::symlink("missing", state.join("overlay")).unwrap();
        let output = f.run_expect_code(
            &[
                "preset",
                "pack",
                "source/app/demo",
                "--output",
                "state/missing/out.tar.gz",
            ],
            1,
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("managed_overlay_read_only"));
        assert!(!state.join("missing").exists());
    }
}

#[test]
fn preset_pack_refuses_manifest_referencing_excluded_fixture() {
    let fixture = pack_fixture_with_app_source("shine.test.toml");
    fixture.run_expect_code(&["preset", "validate", "app/demo"], 0);
    fixture.run_expect_code(
        &["preset", "pack", "app/demo", "--output", "demo.tar.gz"],
        1,
    );
    assert!(!fixture.0.join("demo.tar.gz").exists());
}

#[test]
fn preset_pack_without_author_fixture_validates_after_unpacking() {
    let fixture = pack_fixture_with_app_source("config.toml");
    fixture.run_expect_code(
        &["preset", "pack", "app/demo", "--output", "demo.tar.gz"],
        0,
    );
    let file = fs::File::open(fixture.0.join("demo.tar.gz")).unwrap();
    let extracted = fixture.0.join("extracted");
    tar::Archive::new(flate2::read::GzDecoder::new(file))
        .unpack(&extracted)
        .unwrap();
    let category = extracted.join("preset/app/demo");
    assert_eq!(
        fs::read(category.join("config.toml")).unwrap(),
        b"enabled = true\n"
    );
    assert!(!category.join("shine.test.toml").exists());
    fixture.run_expect_code(&["preset", "validate", "extracted/preset/app/demo"], 0);
}

fn app_hook_pack_fixture(declaration: &str, script: &str) -> Fixture {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    let hook = category.join(script);
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(hook, "#!/bin/sh\n# fixture\n").unwrap();
    fs::write(category.join("config.toml"), "enabled=true\n").unwrap();
    fs::write(category.join("shine.toml"), format!(
        "dest='~/.demo'\npost_install={{script='{declaration}',runtime='native'}}\n[[files]]\nsource='config.toml'\n"
    )).unwrap();
    fixture
}

#[test]
fn preset_pack_matches_app_hook_paths_with_current_directory_components() {
    for (declaration, script) in [
        ("hook.sh", "hook.sh"),
        ("./hook.sh", "hook.sh"),
        ("./scripts/./hook.sh", "scripts/hook.sh"),
    ] {
        let fixture = app_hook_pack_fixture(declaration, script);
        fixture.run_expect_code(&["preset", "validate", "app/demo"], 0);
        fixture.run_expect_code(
            &["preset", "pack", "app/demo", "--output", "demo.tar.gz"],
            0,
        );
        let file = fs::File::open(fixture.0.join("demo.tar.gz")).unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        let expected = PathBuf::from("preset/app/demo").join(script);
        assert!(
            archive
                .entries()
                .unwrap()
                .any(|entry| entry.unwrap().path().unwrap().as_ref() == expected),
            "{declaration} missing from archive"
        );
    }
}

#[test]
fn preset_pack_subdirectory_hook_does_not_declare_root_namesake() {
    let fixture = app_hook_pack_fixture("./scripts/hook.sh", "scripts/hook.sh");
    let root_hook = fixture.0.join("app/demo/hook.sh");
    fs::write(&root_hook, "#!/bin/sh\n# root fixture\n").unwrap();
    let pack = [
        "preset",
        "pack",
        "app/demo",
        "--output",
        "demo.tar.gz",
        "--format",
        "json",
    ];
    let output = fixture.run_expect_code(&pack, 1);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["diagnostics"],
        serde_json::json!(["undeclared_executable_code"])
    );
    let archive = fixture.0.join("demo.tar.gz");
    assert!(!archive.exists());

    fs::rename(root_hook, fixture.0.join("hook.sh")).unwrap();
    fixture.run_expect_code(&pack, 0);
    assert!(archive.is_file());
}

#[test]
fn unpacked_app_plan_resolves_current_directory_in_hook_paths() {
    for (declaration, script) in [
        ("hook.sh", "hook.sh"),
        ("./hook.sh", "hook.sh"),
        ("./scripts/./hook.sh", "scripts/hook.sh"),
    ] {
        let fixture = app_hook_pack_fixture(declaration, script);
        fixture.run_expect_code(
            &["preset", "pack", "app/demo", "--output", "demo.tar.gz"],
            0,
        );
        let file = fs::File::open(fixture.0.join("demo.tar.gz")).unwrap();
        tar::Archive::new(flate2::read::GzDecoder::new(file))
            .unpack(fixture.0.join("unpacked"))
            .unwrap();
        let output = fixture.run_expect_code(
            &[
                "preset",
                "plan",
                "unpacked/preset/app/demo",
                "--platform",
                "macos",
                "--format",
                "json",
            ],
            0,
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["valid"], true, "{report}");
        let plan = &report["plans"][0];
        assert_eq!(plan["target"], "app/demo", "{report}");
        let execute_hook = serde_json::json!({
            "kind": "filesystem", "access": "execute", "path": format!("preset:{script}")
        });
        assert!(
            plan["permissions"]["required"]
                .as_array()
                .unwrap()
                .contains(&execute_hook),
            "{plan}"
        );
    }
}

#[cfg(unix)]
#[test]
fn preset_pack_escapes_text_target_without_changing_bundle_or_force_policy() {
    let fixture = Fixture::new();
    let name = "demo\nFORGED=created\r\t\u{1b}[31m";
    let category = fixture.0.join("app").join(name);
    fs::create_dir_all(&category).unwrap();
    let metadata = "dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.txt'\n";
    fs::write(category.join("shine.toml"), metadata).unwrap();
    fs::write(category.join("config.txt"), "demo").unwrap();
    let mut bundle = None;
    for format in ["text", "json"] {
        let output = fixture.0.join(format!("{format}.tar.gz"));
        for mode in ["create", "blocked", "force"] {
            let mut command = fixture.command();
            command
                .env_remove("SUDO_USER")
                .env("NO_COLOR", "1")
                .args(["preset", "pack"])
                .arg(&category)
                .arg("--output")
                .arg(&output)
                .args(["--format", format]);
            if mode == "blocked" {
                fs::write(&output, "preserve me").unwrap();
            }
            if mode == "force" {
                fs::write(&output, "replace me").unwrap();
                command.arg("--force");
            }
            let result = command.output().unwrap();
            let valid = mode != "blocked";
            assert_eq!(result.status.code(), Some(i32::from(!valid)), "{result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            let text = String::from_utf8(result.stdout).unwrap();
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["target"], format!("app/{name}"));
                assert_eq!(report["valid"], valid);
                if !valid {
                    assert_eq!(report["diagnostics"], serde_json::json!(["output_exists"]));
                }
            } else {
                assert!(
                    text.contains("  Target: app/demo\\nFORGED=created\\r\\t\\u{1b}[31m\n"),
                    "{text:?}"
                );
                assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
                assert!(!text.lines().any(|line| line.starts_with("FORGED=")));
                assert!(text.starts_with(if valid {
                    "Preset pack: created\n"
                } else {
                    "Preset pack: blocked\n"
                }));
                assert_eq!(text.contains("error[output_exists]"), !valid);
                assert_eq!(text.contains("SHA-256:"), valid);
            }
            let bytes = fs::read(&output).unwrap();
            if valid {
                match &bundle {
                    Some(expected) => assert_eq!(&bytes, expected),
                    None => {
                        let mut archive =
                            tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice()));
                        let mut entries = archive.entries().unwrap();
                        let manifest = entries.next().unwrap().unwrap();
                        assert_eq!(
                            manifest.path().unwrap(),
                            std::path::Path::new("shine.bundle.json")
                        );
                        let manifest: serde_json::Value =
                            serde_json::from_reader(manifest).unwrap();
                        assert_eq!(manifest["target"], format!("app/{name}"));
                        bundle = Some(bytes);
                    }
                }
            } else {
                assert_eq!(bytes, b"preserve me");
            }
            assert_eq!(
                fs::read_to_string(category.join("shine.toml")).unwrap(),
                metadata
            );
            assert_eq!(fs::read(category.join("config.txt")).unwrap(), b"demo");
            assert!(!fixture.0.join("state").exists());
        }
    }
}

#[test]
fn preset_pack_rejects_file_parent_traversal_in_text_and_json() {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    let metadata = "dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.txt'\n";
    fs::write(category.join("shine.toml"), metadata).unwrap();
    fs::write(category.join("config.txt"), "demo").unwrap();
    let blocker = fixture.0.join("file");
    fs::write(&blocker, "not a directory").unwrap();
    for format in ["text", "json"] {
        for force in [false, true] {
            let name = format!("{format}-{force}.tar.gz");
            let output = fixture.0.join(&name);
            if force {
                fs::write(&output, "preserve").unwrap();
            }
            let mut command = fixture.command();
            command
                .env("NO_COLOR", "1")
                .args(["preset", "pack"])
                .arg(&category)
                .arg("--output")
                .arg(blocker.join("..").join(&name))
                .args(["--format", format]);
            if force {
                command.arg("--force");
            }

            let refused = command.output().unwrap();

            assert_eq!(refused.status.code(), Some(1), "{refused:?}");
            assert!(refused.stderr.is_empty(), "{refused:?}");
            let text = String::from_utf8(refused.stdout).unwrap();
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["valid"], false);
                assert_eq!(
                    report["diagnostics"],
                    serde_json::json!(["output_write_failed"])
                );
                assert_eq!(report["files"], 0);
                assert_eq!(report["archive_bytes"], 0);
                assert!(
                    report
                        .get("bundle_sha256")
                        .is_none_or(|value| value.is_null())
                );
            } else {
                assert!(text.contains("Preset pack: blocked"), "{text}");
                assert!(text.contains("error[output_write_failed]"), "{text}");
                assert!(!text.contains("created"), "{text}");
            }
            if force {
                assert_eq!(fs::read(output).unwrap(), b"preserve");
            } else {
                assert!(!output.exists());
            }
            assert_eq!(fs::read(&blocker).unwrap(), b"not a directory");
            assert_eq!(
                fs::read_to_string(category.join("shine.toml")).unwrap(),
                metadata
            );
            assert_eq!(fs::read(category.join("config.txt")).unwrap(), b"demo");
            assert!(!fixture.0.join("state").exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn preset_pull_preserves_selected_path_and_exit_contract() {
    for selected_name in ["selected ", "selected\nFORGED=git\r\t\u{1b} "] {
        let fixture = Fixture::new();
        let source = fixture.0.join("source");
        let selected = fixture.0.join(selected_name);
        let neighbor = fixture.0.join("selected");
        let git = |dir: &std::path::Path, args: &[&str]| {
            let output = fixture
                .configure(Command::new("git"))
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        };
        git(&fixture.0, &["init", source.to_str().unwrap()]);
        git(&source, &["config", "user.name", "Shine Tests"]);
        git(&source, &["config", "user.email", "shine@example.invalid"]);
        fs::write(source.join("preset.txt"), "one\n").unwrap();
        git(&source, &["add", "preset.txt"]);
        git(&source, &["commit", "-m", "initial"]);
        for dir in [&selected, &neighbor] {
            git(
                &fixture.0,
                &["clone", source.to_str().unwrap(), dir.to_str().unwrap()],
            );
        }
        let state = fixture.0.join("state");
        fs::create_dir_all(&state).unwrap();
        fs::write(
            state.join("config.toml"),
            format!(
                "schema_version=3\npresets_overlay_dir={}\n",
                toml::Value::String(selected.to_str().unwrap().into())
            ),
        )
        .unwrap();
        // The implicit base aliases the selected manual overlay.
        std::os::unix::fs::symlink(&selected, state.join("presets")).unwrap();
        fixture.cache_stable_version("state");
        let pull = || fixture.run_no_color(&["preset", "pull"]);
        fs::write(selected.join("preset.txt"), "user changes\n").unwrap();

        let refused = pull();

        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        let stderr = String::from_utf8(refused.stderr).unwrap();
        assert!(stderr.contains("uncommitted changes"), "{stderr}");
        assert!(!selected.join(".git/FETCH_HEAD").exists());
        assert!(!neighbor.join(".git/FETCH_HEAD").exists());
        assert_eq!(
            fs::read(selected.join("preset.txt")).unwrap(),
            b"user changes\n"
        );
        git(&selected, &["checkout", "--", "preset.txt"]);
        fs::write(source.join("preset.txt"), "two\n").unwrap();
        git(&source, &["commit", "-am", "update"]);

        let updated = pull();

        assert_eq!(updated.status.code(), Some(0), "{updated:?}");
        assert!(updated.stderr.is_empty(), "{updated:?}");
        let stdout = String::from_utf8(updated.stdout).unwrap();
        assert!(stdout.contains("preset source updated"), "{stdout}");
        assert_eq!(fs::read(selected.join("preset.txt")).unwrap(), b"two\n");
        assert_eq!(fs::read(neighbor.join("preset.txt")).unwrap(), b"one\n");
        assert!(!neighbor.join(".git/FETCH_HEAD").exists());
        let verbose = fixture.run_no_color(&["update", "--pull", "--verbose"]);
        assert!(verbose.status.success(), "{verbose:?}");
        let text = String::from_utf8(verbose.stdout).unwrap();
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(
            !text.lines().any(|line| line.starts_with("FORGED=")),
            "{text:?}"
        );
        assert!(
            text.contains("same repository:") && text.contains("Pulling preset source from"),
            "{text}"
        );
        assert_eq!(fs::read(selected.join("preset.txt")).unwrap(), b"two\n");
        assert_eq!(fs::read(neighbor.join("preset.txt")).unwrap(), b"one\n");
    }
}

fn shell_query_fixture() -> Fixture {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let category = state.join("presets/shell/good");
    fs::create_dir_all(&category).unwrap();
    fs::write(category.join("hello.sh"), "# Hello from good\n").unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    fixture.cache_stable_version("state");
    fixture
}

fn shell_query(fixture: &Fixture, args: &[&str]) -> Output {
    fixture
        .command()
        .env("SHELL", "zsh")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap()
}

fn write_shell_query_receipts(fixture: &Fixture, entries: &[(&str, &str)]) {
    let state = fixture.0.join("state");
    let mut receipt = String::from("schema_version = 2\n");
    for (category, command) in entries {
        let path = state
            .join("installed/shell")
            .join(category)
            .join(format!("{command}.sh"));
        let source = toml::Value::try_from(&path).unwrap();
        receipt.push_str(&format!(
            r#"
[[entries]]
category = '{category}'
command = '{command}'
mode = 'snapshot'
source_path = {source}
rendered_path = {source}
runtime = 'native'
content_hash = 0
"#
        ));
    }
    fs::write(state.join("shell-manifest.toml"), receipt).unwrap();
}

fn complete_words(fixture: &Fixture, words: &[&str]) -> Vec<String> {
    complete_words_in(fixture, &fixture.0, words)
}

fn complete_words_in(fixture: &Fixture, cwd: &std::path::Path, words: &[&str]) -> Vec<String> {
    complete_command(fixture.command().current_dir(cwd), words)
}

fn prepare_completion(cmd: &mut Command, words: &[impl AsRef<std::ffi::OsStr>]) {
    cmd.env("SHELL", "zsh")
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .env("_CLAP_IFS", "\n")
        .args(["--", "shine"])
        .args(words);
}

fn complete_command(cmd: &mut Command, words: &[impl AsRef<std::ffi::OsStr>]) -> Vec<String> {
    prepare_completion(cmd, words);
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn workspace_completion_fixture() -> Fixture {
    let fixture = Fixture::new();
    for (file, group) in [
        ("shine.workspace.toml", "localonly"),
        ("other.toml", "chosenonly"),
    ] {
        fs::write(fixture.0.join(file), format!(
            "version=3\n[env]\n[[file_groups.{group}.files]]\nsource='file.enc'\ntarget='file'\n"
        )).unwrap();
    }
    fixture
}

#[test]
fn file_group_completion_uses_explicit_workspace() {
    let fixture = workspace_completion_fixture();
    let words = [
        "env",
        "run",
        "--workspace",
        "other.toml",
        "--file-group",
        "",
    ];
    assert_eq!(complete_words(&fixture, &words), ["chosenonly"]);

    let other = fixture.0.join("other.toml");
    fs::write(&other, "invalid = [").unwrap();
    assert!(complete_words(&fixture, &words).is_empty());
    fs::remove_file(other).unwrap();
    assert!(complete_words(&fixture, &words).is_empty());
}

#[test]
fn file_group_completion_discovers_nearest_workspace_from_subdirectory() {
    let fixture = workspace_completion_fixture();
    let child = fixture.0.join("subdir");
    fs::create_dir(&child).unwrap();
    let words = ["env", "run", "--file-group", ""];
    assert_eq!(complete_words_in(&fixture, &child, &words), ["localonly"]);
}

#[test]
fn invalid_nearest_workspace_never_selects_parent_for_completion_or_migration() {
    let f = workspace_completion_fixture();
    let child = f.0.join("subdir");
    fs::create_dir(&child).unwrap();
    let nearest = child.join("shine.workspace.toml");
    let check = || {
        let before = upgrade_tree_state(&f.0);
        let words = ["env", "run", "--file-group", ""];
        assert!(complete_words_in(&f, &child, &words).is_empty());
        let result = f.run_in(&child, &["state", "migrate", "--dry-run"]);
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert!(String::from_utf8_lossy(&result.stderr).contains("shine.workspace.toml"));
        assert_eq!(upgrade_tree_state(&f.0), before);
    };
    fs::create_dir(&nearest).unwrap();
    check();
    #[cfg(unix)]
    {
        fs::remove_dir(&nearest).unwrap();
        std::os::unix::fs::symlink("missing", &nearest).unwrap();
        check();
    }
}

#[test]
fn registry_only_commands_do_not_consult_runtime_schema() {
    let f = Fixture::with_cached_version();
    fs::write(f.0.join("state/config.toml"), "schema_version=0").unwrap();
    let before = upgrade_tree_state(&f.0);
    let warning = "Runtime config schema is behind";
    let list = f.run_expect_code(&["list"], 0);
    assert!(String::from_utf8_lossy(&list.stderr).contains(warning));
    for args in [
        &["task", "list"][..],
        &[
            "env",
            "run",
            "--no-workspace",
            "--",
            env!("CARGO_BIN_EXE_shine"),
            "--version",
        ],
    ] {
        let out = f.run_expect_code(args, 0);
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(warning),
            "{out:?}"
        );
    }
    assert_eq!(upgrade_tree_state(&f.0), before);
}

#[test]
fn workspace_previews_and_plain_exports_do_not_consume_project_env() {
    let f = Fixture::new();
    fs::write(f.0.join("shine.config.toml"), "PRIVATE_CANARY=[").unwrap();
    fs::write(f.0.join("shine.env.toml"), "SIDECAR_CANARY=[").unwrap();
    fs::write(f.0.join("shine.workspace.toml"), "version=3\n[env]\ndefault_mode='dev'\nfiles=['source.toml']\n[[file_groups.demo.files]]\nsource='file.enc'\ntarget='file'\n").unwrap();
    fs::write(
        f.0.join("source.toml"),
        "version=1\n[plain]\nPUBLIC='from_workspace'\n",
    )
    .unwrap();
    fs::write(f.0.join("file.enc"), "fake").unwrap();
    let export = [
        "env",
        "workspace",
        "export",
        "--format",
        "dotenv",
        "--mode",
        "dev",
        "--output",
        "out.env",
    ];
    let before = upgrade_tree_state(&f.0);
    for args in [
        &[&export[..], &["--dry-run", "--include-secrets"]].concat()[..],
        &[
            "env",
            "workspace",
            "export",
            "--format",
            "files",
            "--file-group",
            "demo",
            "--mode",
            "dev",
            "--dry-run",
        ],
        &[
            "env",
            "run",
            "--file-group",
            "demo",
            "--dry-run",
            "--",
            "never-run",
        ],
    ] {
        let out = f.run_expect_code(args, 0);
        assert!(out.stderr.is_empty(), "{out:?}");
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
    let out = f.run_expect_code(&[&export[..], &["--include-secrets"]].concat(), 1);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("CANARY"));
    assert_eq!(upgrade_tree_state(&f.0), before);
    f.run_expect_code(&export, 0);
    assert!(
        fs::read_to_string(f.0.join("out.env"))
            .unwrap()
            .contains("from_workspace")
    );
    fs::remove_file(f.0.join("file.enc")).unwrap();
    fs::write(f.0.join("file"), "private").unwrap();
    let before = upgrade_tree_state(&f.0);
    f.run_expect_code(
        &["env", "secret", "seal", "--file-group", "demo", "--dry-run"],
        0,
    );
    assert_eq!(upgrade_tree_state(&f.0), before);
    fs::write(f.0.join("shine.config.toml"), "[env]\n").unwrap();
    let exe = env!("CARGO_BIN_EXE_shine");
    f.run_expect_code(&["env", "run", "--", exe, "--version"], 0);
    let out = f.run_expect_code(
        &["env", "run", "--with", "PUBLIC", "--", exe, "--version"],
        1,
    );
    assert!(out.stdout.is_empty() && !String::from_utf8_lossy(&out.stderr).contains("CANARY"));
    assert!(!f.0.join("state").exists());
}

#[test]
fn invalid_managed_overlay_stops_source_discovery_but_not_receipt_completion() {
    let f = shell_query_fixture();
    let state = f.0.join("state");
    fs::create_dir_all(state.join("presets/app/base")).unwrap();
    write_shell_query_receipts(&f, &[("retired", "old")]);
    fs::write(
        state.join("app-manifest.toml"),
        "[[entries]]\nsource='app/old-app/config.txt'\n",
    )
    .unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_git='fixture'\n",
    )
    .unwrap();
    let words = ["app", "install", "b"];
    assert_eq!(complete_words(&f, &words), ["base"]);
    let mirror = state.join("overlay");
    let check = || {
        let before = upgrade_tree_state(&f.0);
        assert!(complete_words(&f, &words).is_empty());
        assert!(complete_words(&f, &["app", "install", "fore"]).is_empty());
        let output = f.run_expect_code(&["preset", "migrate", "--dry-run"], 1);
        assert_stderr_contains(&output, "managed overlay");
        for verb in ["update", "upgrade", "uninstall"] {
            assert_eq!(
                complete_words(&f, &[verb, "shell/"]),
                ["shell/retired", "shell/retired/old"]
            );
        }
        assert_eq!(
            complete_words(&f, &["shell", "uninstall", "ret"]),
            ["retired", "retired/old"]
        );
        assert_eq!(complete_words(&f, &["uninstall", "app/"]), ["app/old-app"]);
        assert_eq!(
            complete_words(&f, &["app", "uninstall", "old"]),
            ["old-app"]
        );
        assert_eq!(upgrade_tree_state(&f.0), before);
    };
    fs::write(&mirror, "unrelated").unwrap();
    check();
    #[cfg(unix)]
    {
        fs::remove_file(&mirror).unwrap();
        fs::create_dir_all(f.0.join("other/app/foreign")).unwrap();
        std::os::unix::fs::symlink("../other", &mirror).unwrap();
        check();
    }
}

#[cfg(unix)]
#[test]
fn completion_keeps_receipts_without_falling_back_through_an_unreadable_overlay() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = shell_query_fixture();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    fs::create_dir_all(state.join("presets/app/base")).unwrap();
    fs::create_dir_all(mirror.join("app/new")).unwrap();
    fs::create_dir_all(mirror.join("shell/good")).unwrap();
    fs::write(
        mirror.join("shell/good/shine.toml"),
        "[[files]]\nsource='hello.sh'\ntarget='replacement'\n",
    )
    .unwrap();
    fs::write(state.join("config.toml"), "presets_overlay_git='fixture'\n").unwrap();
    fs::write(
        state.join("app-manifest.toml"),
        "[[entries]]\nsource='app/old/config.txt'\n",
    )
    .unwrap();
    write_shell_query_receipts(&f, &[("old", "tool")]);
    let before = upgrade_tree_state(&f.0);
    assert_eq!(
        complete_words(&f, &["install", "app/"]),
        ["app/base", "app/new"]
    );
    assert_eq!(
        complete_words(&f, &["install", "shell/good/"]),
        ["shell/good/replacement"]
    );
    for (domain, expected) in [("app", &["old"][..]), ("shell", &["old", "old/tool"][..])] {
        let prefix = format!("{domain}/");
        for (path, mode) in [
            (mirror.clone(), 0o000),
            (mirror.clone(), 0o111),
            (mirror.join(domain), 0o000),
        ] {
            let permissions = fs::metadata(&path).unwrap().permissions();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            let [install, uninstall, available, mixed] = [
                &["install", &prefix][..],
                &["uninstall", &prefix][..],
                &[domain, "install", ""],
                &[domain, "uninstall", ""],
            ]
            .map(|words| {
                let mut names = complete_words(&f, words);
                names.retain(|name| !name.starts_with('-'));
                names
            });
            fs::set_permissions(&path, permissions).unwrap();
            assert!(install.is_empty(), "{path:?} {mode:o}: {install:?}");
            assert!(available.is_empty(), "{path:?} {mode:o}: {available:?}");
            assert_eq!(
                uninstall,
                expected
                    .iter()
                    .map(|s| format!("{prefix}{s}"))
                    .collect::<Vec<_>>()
            );
            assert_eq!(mixed, expected);
        }
    }
    assert_eq!(upgrade_tree_state(&f.0), before);
}

#[cfg(unix)]
#[tokio::test]
async fn completion_omits_shadowed_metadata_when_overlay_lookup_fails() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let app = app_capability_completion_fixture();
    let (sys, os) = sys_shell_selection_fixture().await;
    let state = sys.0.join("state");
    fs::write(state.join("config.toml"), "presets_overlay_git='fixture'\n").unwrap();
    let sys_dir = state.join("overlay/sys").join(os);
    fs::create_dir_all(&sys_dir).unwrap();
    for (f, path, words, base) in [
        (&sys, sys_dir, ["sys", "enable", "man"], "managed"),
        (
            &app,
            app.0.join("state/overlay/app/demo"),
            ["app", "refresh", "de"],
            "demo",
        ),
    ] {
        assert_eq!(complete_words(f, &words), [base]);
        fs::write(path.join("shine.toml"), "metadata_schema_version=2\n").unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let names = complete_words(f, &words);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(names.is_empty(), "{words:?}: {names:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn completion_skips_fifo_receipts_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;
    for (domain, words, expected) in [
        ("app", &["uninstall", "old"][..], "old-shell"),
        ("shell", &["uninstall", "old"][..], "old-app"),
        ("sys", &["sys", "disable", "old"][..], ""),
    ] {
        let f = shell_query_fixture();
        let state = f.0.join("state");
        if domain == "app" {
            write_shell_query_receipts(&f, &[("old-shell", "tool")]);
        } else if domain == "shell" {
            fs::write(
                state.join("app-manifest.toml"),
                "[[entries]]\nsource='app/old-app/config.txt'\n",
            )
            .unwrap();
        }
        let path = state.join(format!("{domain}-manifest.toml"));
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the fixture owns the NUL-terminated path for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let before = upgrade_tree_state(&f.0);
        let mut cmd = f.command();
        prepare_completion(&mut cmd, words);
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.kill_on_drop(true);
        let out = tokio::time::timeout(std::time::Duration::from_secs(10), cmd.output())
            .await
            .unwrap_or_else(|_| panic!("completion waited for a writer on {path:?}"))
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), expected);
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
}

#[test]
fn app_install_completion_uses_external_base_even_without_app_directory() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    fs::create_dir_all(state.join("presets/shell")).unwrap();
    let words = ["app", "install", ""];
    let base_only = complete_words(&fixture, &words);
    assert!(
        !base_only.iter().any(|name| name == "starship"),
        "{base_only:?}"
    );

    let demo = state.join("overlay/app/demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(demo.join("config.txt"), "demo").unwrap();
    fs::write(
        state.join("config.toml"),
        "presets_overlay_dir = 'overlay'\n",
    )
    .unwrap();
    let with_overlay = complete_words(&fixture, &words);
    assert!(
        with_overlay.iter().any(|name| name == "demo"),
        "{with_overlay:?}"
    );
    assert!(
        !with_overlay.iter().any(|name| name == "starship"),
        "{with_overlay:?}"
    );
}

fn app_capability_completion_fixture() -> Fixture {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let base = state.join("presets/app/demo");
    fs::create_dir_all(&base).unwrap();
    fs::write(
        base.join("shine.toml"),
        r#"metadata_schema_version = 2
dest = '~/.demo'
[artifact]
script = 'build.ts'
teardown = 'remove.ts'
[[files]]
source = 'config.txt'
[files.generator]
script = 'generate.ts'
when_env = 'GENERATE'
env = [{ source = 'GENERATE', sensitivity = 'plain' }]
"#,
    )
    .unwrap();
    fs::write(base.join("config.txt"), "base").unwrap();
    for script in ["build.ts", "remove.ts", "generate.ts"] {
        fs::write(base.join(script), "// fixture").unwrap();
    }
    fs::create_dir_all(state.join("overlay/app/demo")).unwrap();
    fs::write(
        state.join("config.toml"),
        "presets_overlay_dir = 'overlay'\n",
    )
    .unwrap();
    fixture
}

fn assert_demo_capability_completions(fixture: &Fixture, expected: bool) {
    for words in [
        &["app", "artifact", "apply", ""][..],
        &["app", "artifact", "remove", ""],
        &["app", "refresh", ""],
    ] {
        let names = complete_words(fixture, words);
        assert_eq!(
            names.iter().any(|name| name == "demo"),
            expected,
            "{words:?}: {names:?}"
        );
    }
}

#[test]
fn app_completion_overlay_manifest_removes_shadowed_capabilities() {
    let fixture = app_capability_completion_fixture();
    fs::write(
        fixture.0.join("state/overlay/app/demo/shine.toml"),
        "metadata_schema_version=2\ndest='~/.demo'\n[[files]]\nsource='config.txt'\n",
    )
    .unwrap();
    let names = complete_words(&fixture, &["app", "install", ""]);
    assert!(names.iter().any(|name| name == "demo"), "{names:?}");
    assert_demo_capability_completions(&fixture, false);
}

#[test]
fn app_completion_data_only_overlay_inherits_manifest_capabilities() {
    let fixture = app_capability_completion_fixture();
    fs::write(
        fixture.0.join("state/overlay/app/demo/config.txt"),
        "overlay",
    )
    .unwrap();
    assert_demo_capability_completions(&fixture, true);
}

#[test]
fn shell_query_skips_uninstalled_template_content() {
    let fixture = shell_query_fixture();
    let category = fixture.0.join("state/presets/shell/optional");
    fs::create_dir_all(&category).unwrap();
    fs::write(
        category.join("shine.toml"),
        "[[files]]\nsource='optional.sh'\ntransforms=['template']\n",
    )
    .unwrap();
    fs::write(category.join("optional.sh"), "# @@UNSET_OPTIONAL_INPUT@@\n").unwrap();
    for args in [
        &["update"][..],
        &["shell", "info", "good/hello"],
        &["info", "shell/good/hello"],
    ] {
        let output = shell_query(&fixture, args);
        assert!(output.status.success(), "{output:?}");
    }
    write_shell_query_receipts(&fixture, &[("optional", "optional")]);
    let output = shell_query(&fixture, &["update", "shell/optional/optional"]);
    assert!(!output.status.success(), "{output:?}");
    assert_stderr_contains(&output, "UNSET_OPTIONAL_INPUT");
}

#[test]
fn shell_query_resolves_unique_available_shorthand() {
    let fixture = shell_query_fixture();
    for target in ["good", "hello", "good/hello", "shell/good/hello"] {
        let output = shell_query(&fixture, &["info", target]);
        assert!(output.status.success(), "{output:?}");
        assert_stdout_contains(&output, "Hello from good");
    }
    let app = fixture.0.join("state/presets/app/good");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("config.txt"), "demo").unwrap();
    let output = shell_query(&fixture, &["info", "good"]);
    assert!(!output.status.success());
    assert_stderr_contains(&output, "ambiguous");
    fs::write(app.join("shine.toml"), "dest = [").unwrap();
    let invalid = shell_query(&fixture, &["info", "good"]);
    assert!(!invalid.status.success());
    assert_stderr_contains(&invalid, "parse");
}

#[test]
#[cfg(unix)]
fn completion_never_uses_the_environment_for_an_invalid_config_dir_operand() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    fs::create_dir(f.0.join("state")).unwrap();
    fs::write(
        f.0.join("state/tasks.toml"),
        "[tasks.fallback]\ncommand=['echo']\n",
    )
    .unwrap();
    let bad = OsStr::from_bytes(b"bad-\xff");
    for mut words in [
        vec![OsStr::new("--config-dir"), bad],
        vec![OsStr::from_bytes(b"--config-dir=bad-\xff")],
    ] {
        words.extend(["task", "info", ""].map(OsStr::new));
        let names = complete_command(&mut f.command(), &words);
        assert!(!names.iter().any(|n| n == "fallback"), "{names:?}");
    }
    let names = complete_command(
        f.command().env("SHINE_CONFIG_DIR", bad),
        &["--config-dir=state", "task", "info", ""],
    );
    assert!(names.iter().any(|n| n == "fallback"), "{names:?}");
}

#[test]
fn shell_query_completion_honors_explicit_config_dir() {
    let fixture = Fixture::new();
    for dir in ["state", "other state"] {
        let path = fixture.0.join(dir);
        fs::create_dir_all(&path).unwrap();
        let task = if dir == "state" {
            "default-task"
        } else {
            "other-task"
        };
        fs::write(
            path.join("tasks.toml"),
            format!("[tasks.{task}]\ncommand=['echo']\n"),
        )
        .unwrap();
    }
    for args in [
        vec!["--config-dir", "other state", "task", "info", ""],
        vec!["task", "info", "--config-dir=other state", ""],
    ] {
        let names = complete_words(&fixture, &args);
        assert!(names.iter().any(|n| n == "other-task"), "{names:?}");
        assert!(!names.iter().any(|n| n == "default-task"));
    }
    assert!(!fixture.0.join("other state/config.toml").exists());
}

#[test]
fn uninstall_completion_combines_available_and_installed_targets_in_command_syntax() {
    let f = Fixture::new();
    let state = f.0.join("state");
    for (root, label) in [("presets", "both"), ("overlay", "new")] {
        let app = state.join(root).join(format!("app/{label}-app"));
        let shell = state.join(root).join(format!("shell/{label}-shell"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&shell).unwrap();
        fs::write(
            app.join("shine.toml"),
            "dest='~/.example'\n[[files]]\nsource='config.txt'\n",
        )
        .unwrap();
        fs::write(app.join("config.txt"), "fixture").unwrap();
        fs::write(
            shell.join("shine.toml"),
            "[[files]]\nsource='tool.sh'\ntarget='tool'\n",
        )
        .unwrap();
        fs::write(shell.join("tool.sh"), "# fixture").unwrap();
    }
    fs::write(state.join("config.toml"), "presets_overlay_dir='overlay'\n").unwrap();
    let mut app_manifest = String::from("schema_version=2\n");
    for name in ["both-app", "old-app"] {
        let destination = toml::Value::try_from(f.0.join(name)).unwrap();
        app_manifest.push_str(&format!("[[entries]]\nsource='app/{name}/config.txt'\ndestination={destination}\ncontent_hash=0\n"));
    }
    fs::write(state.join("app-manifest.toml"), app_manifest).unwrap();
    write_shell_query_receipts(&f, &[("both-shell", "tool"), ("old-shell", "old-tool")]);

    for verb in ["install", "uninstall"] {
        let mut apps = vec!["both-app", "new-app"];
        let mut shells = vec![("both-shell", "tool"), ("new-shell", "tool")];
        if verb == "uninstall" {
            apps.push("old-app");
            shells.push(("old-shell", "old-tool"));
        }
        let mut top = Vec::new();
        let mut shell_targets = Vec::new();
        for app in &apps {
            top.extend([app.to_string(), format!("app/{app}")]);
        }
        for (category, command) in shells {
            top.extend([
                category.to_owned(),
                format!("shell/{category}"),
                format!("shell/{category}/{command}"),
            ]);
            shell_targets.extend([category.to_owned(), format!("{category}/{command}")]);
        }
        for (words, mut expected) in [
            (vec![verb, ""], top),
            (
                vec!["app", verb, ""],
                apps.into_iter().map(str::to_owned).collect(),
            ),
            (vec!["shell", verb, ""], shell_targets),
        ] {
            let mut output = complete_words(&f, &words);
            // An empty operand also offers flags. Keep every target row, including duplicates.
            output.retain(|name| !name.starts_with('-'));
            output.sort();
            expected.sort();
            assert_eq!(output, expected, "{words:?}");
        }
    }
}

#[test]
#[cfg(unix)]
fn uninstall_completion_includes_categories_owned_only_by_private_app_receipts() {
    use std::os::unix::fs::PermissionsExt;

    let (fixture, state) = Fixture::with_empty_state();
    let state = state.canonicalize().unwrap();
    let receipt = state.join("app-secret-manifest.json");
    let store = serde_json::json!({"version": 2, "entries": [{
        "category": "retired-secrets",
        "source": "private.age",
        "target": state.join("private-target"),
        "source_version": "v1",
        "fingerprint": "fixture",
        "permissions": { "mode": 0o600 }
    }]});
    fs::write(&receipt, store.to_string()).unwrap();
    let dir = state.to_str().unwrap();
    let complete = |words: &[&str]| {
        let mut args = vec!["--config-dir", dir];
        args.extend_from_slice(words);
        complete_words(&fixture, &args)
    };
    fs::set_permissions(&receipt, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        complete(&["uninstall", "app/retired"]),
        ["app/retired-secrets"]
    );
    assert_eq!(
        complete(&["app", "uninstall", "retired"]),
        ["retired-secrets"]
    );
    assert!(complete(&["app", "install", "retired"]).is_empty());
    assert!(!state.join("app-secret-fingerprint.key").exists());

    fs::write(state.join("config.toml"), "presets_overlay_git='fixture'\n").unwrap();
    fs::write(state.join("overlay"), "not a checkout").unwrap();
    assert_eq!(
        complete(&["app", "uninstall", "retired"]),
        ["retired-secrets"]
    );
    fs::set_permissions(&receipt, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(complete(&["app", "uninstall", "retired"]).is_empty());
}

#[test]
fn shell_query_update_completion_uses_installed_commands() {
    let fixture = shell_query_fixture();
    write_shell_query_receipts(&fixture, &[("retired", "old")]);
    for verb in ["update", "upgrade"] {
        assert_eq!(
            complete_words(&fixture, &[verb, "shell/"]),
            ["shell/retired", "shell/retired/old"]
        );
    }
}

#[test]
fn shell_query_completion_uses_effective_commands() {
    let fixture = shell_query_fixture();
    let state = fixture.0.join("state");
    let shell = state.join("presets/shell");
    let nested = shell.join("legacy/sub");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("subtool.sh"), "# nested").unwrap();
    fs::write(nested.join("pwsh.ps1"), "# PowerShell").unwrap();
    let overlay = state.join("overlay/shell/good");
    fs::create_dir_all(&overlay).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='overlay'\n",
    )
    .unwrap();
    let inactive_os = if cfg!(windows) { "linux" } else { "windows" };
    let manifest = format!(
        r#"[[files]]
source = 'hello.sh'
target = 'renamed'
[[files]]
source = 'other.sh'
platforms = ['{inactive_os}']
"#
    );
    fs::write(overlay.join("shine.toml"), manifest).unwrap();
    fs::write(overlay.join("other.sh"), "# inactive").unwrap();
    let list = shell_query(&fixture, &["shell", "list"]);
    assert!(list.status.success(), "{list:?}");
    let catalog = String::from_utf8(list.stdout).unwrap();
    for expected in ["renamed", "subtool"] {
        assert!(
            catalog
                .lines()
                .any(|line| line.split_whitespace().next() == Some(expected)),
            "{catalog}"
        );
    }
    assert_eq!(
        complete_words(&fixture, &["shell", "install", "good/"]),
        ["good/renamed"]
    );
    assert_eq!(
        complete_words(&fixture, &["shell", "install", "legacy/"]),
        ["legacy/subtool"]
    );
}

#[test]
fn external_overlay_completion_matches_catalog_without_loading_trust_or_writing_state() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let overlay = fixture.0.join("overlay");
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    for (root, name) in [(state.join("presets"), "base"), (overlay.clone(), "extra")] {
        let category = root.join("shell").join(name);
        fs::create_dir_all(&category).unwrap();
        fs::write(
            category.join("shine.toml"),
            format!("[[files]]\nsource = '{script}'\ntarget = 'tool'\n"),
        )
        .unwrap();
        fs::write(category.join(script), "# never executed\n").unwrap();
    }
    let config = format!(
        "schema_version = 3\npresets_overlay_dir = {:?}\n",
        overlay.to_str().unwrap()
    );
    fs::write(state.join("config.toml"), &config).unwrap();
    // Keep the catalog comparison offline; completion itself must not recreate this cache.
    let cache = state.join("update-check.json");
    fixture.cache_stable_version("state");
    let catalog = fixture.run_expect_code(&["shell", "list"], 0);
    assert!(catalog.stderr.is_empty(), "{catalog:?}");
    let text = String::from_utf8(catalog.stdout).unwrap();
    assert!(text.contains("base") && text.contains("extra"), "{text}");
    fs::remove_file(&cache).unwrap();

    // Completion runs before runtime construction, including trust-store parsing.
    fs::write(state.join("trust.toml"), "malformed [").unwrap();
    let completed = fixture
        .command()
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", "3")
        .env("_CLAP_IFS", "\n")
        .args(["--", "shine", "shell", "install", ""])
        .output()
        .unwrap();
    assert_eq!(completed.status.code(), Some(0), "{completed:?}");
    assert!(completed.stderr.is_empty(), "{completed:?}");
    let values = String::from_utf8(completed.stdout).unwrap();
    for expected in ["base", "base/tool", "extra", "extra/tool"] {
        assert!(values.lines().any(|line| line == expected), "{values}");
    }
    assert!(!values.contains("proxy"), "{values}");
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
    assert_eq!(
        fs::read_to_string(state.join("trust.toml")).unwrap(),
        "malformed ["
    );
    for absent in [
        "shell-manifest.toml",
        "app-manifest.toml",
        "installed",
        "update-check.json",
    ] {
        assert!(!state.join(absent).exists(), "unexpected {absent}");
    }
}

#[test]
#[cfg(unix)]
fn app_generator_notes_keep_stderr_and_hook_notes_keep_stdout() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/app/demo");
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&preset).unwrap();
    let dest = toml::Value::String(destination.to_string_lossy().into_owned());
    fs::write(preset.join("shine.toml"), format!(
        "metadata_schema_version = 2\ndest = {dest}\npost_install = {{ command = '/bin/sh', args = ['-c', 'printf HOOK_STDOUT_NOTE'], show_output = true }}\npost_upgrade = {{ command = '/bin/sh', args = ['-c', 'printf HOOK_STDOUT_NOTE'], show_output = true }}\n[permissions]\nschema_version = 1\ncommands = ['/bin/sh']\nfilesystem = [{{ access = ['execute'], base = 'preset', path = 'generate.sh' }}]\nenvironment = [{{ name = 'ENABLE', sensitivity = 'plain' }}]\n[[files]]\nsource = 'config.txt'\ngenerator = {{ script = 'generate.sh', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], when_env = 'ENABLE' }}\n"
    )).unwrap();
    fs::write(preset.join("config.txt"), "fallback").unwrap();
    let script = preset.join("generate.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s' \"$ENABLE\"\nprintf 'GENERATOR_STDERR_NOTE\\nsecond line\\n' >&2\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let config = state.join("config.toml");
    fs::write(&config, "schema_version = 3\n[env]\nENABLE = '1'\n").unwrap();
    let trusted = fixture.run_no_color(&["trust", "grant", "app/demo", "--yes"]);
    assert!(trusted.status.success(), "{trusted:?}");
    let trust = fs::read(state.join("trust.toml")).unwrap();
    for (value, args) in [
        ("1", vec!["app", "install", "demo", "--yes"]),
        ("2", vec!["upgrade", "app/demo", "--yes", "--verbose"]),
        ("3", vec!["app", "refresh", "demo", "config.txt", "--yes"]),
    ] {
        let contents = format!("schema_version = 3\n[env]\nENABLE = '{value}'\n");
        fs::write(&config, &contents).unwrap();
        let output = fixture.run_expect_code(&args, 0);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "     GENERATOR_STDERR_NOTE\n     second line\n"
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("HOOK_STDOUT_NOTE"), "{output:?}");
        assert!(!text.contains("GENERATOR_STDERR_NOTE"), "{output:?}");
        assert_eq!(
            fs::read(destination.join("config.txt")).unwrap(),
            value.as_bytes()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), contents);
        assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
        assert!(!state.join("app-operation-journal.toml").exists());
    }
    // A no-op refresh still renders the note without changing content or receipts.
    let manifest = fs::read(state.join("app-manifest.toml")).unwrap();
    let noop = fixture.run_expect_code(&["app", "refresh", "demo", "--yes"], 0);
    assert!(String::from_utf8_lossy(&noop.stdout).contains("Already up to date"));
    assert_eq!(
        String::from_utf8_lossy(&noop.stderr),
        "     GENERATOR_STDERR_NOTE\n     second line\n"
    );
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), manifest);
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"3");

    fs::write(&config, "schema_version = 3\n").unwrap();
    let skipped = fixture.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(
        String::from_utf8_lossy(&skipped.stderr).trim(),
        "! app/demo/config.txt: generator input missing, skipped update"
    );
    let stdout = String::from_utf8_lossy(&skipped.stdout);
    assert!(
        !stdout.contains("HOOK_STDOUT_NOTE") && !stdout.contains("user-modified"),
        "{stdout}"
    );
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), manifest);
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"3");
}

#[test]
fn shell_install_preview_labels_candidates_without_changing_conflict_policy() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/shell/demo");
    fs::create_dir_all(&preset).unwrap();
    let source = if cfg!(windows) { "run.ps1" } else { "run.sh" };
    fs::write(
        preset.join("shine.toml"),
        format!("[[files]]\nsource = '{source}'\ntarget = 'demo-run'\n"),
    )
    .unwrap();
    fs::write(preset.join(source), "# fixture; never executed\n").unwrap();
    let config = "schema_version = 3\n";
    fs::write(state.join("config.toml"), config).unwrap();
    fs::create_dir_all(state.join("bin")).unwrap();
    let launcher = state.join("bin").join(if cfg!(windows) {
        "demo-run.ps1"
    } else {
        "demo-run"
    });
    fs::write(&launcher, "foreign launcher\n").unwrap();
    fixture.run_expect_code(&["trust", "grant", "shell/demo/demo-run", "--yes"], 0);
    let trust = fs::read(state.join("trust.toml")).unwrap();
    for flags in [vec![], vec!["--replace-managed"], vec!["--verbose"]] {
        let mut args = vec!["shell", "install", "demo", "--dry-run"];
        args.extend(flags);
        let output = fixture.run_expect_code(&args, 0);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("link candidates only (not a security Plan)"),
            "{text}"
        );
        assert!(text.contains("Link candidate demo-run:"), "{text}");
        assert!(text.contains("--replace-managed effects"), "{text}");
        assert!(
            text.contains("--verbose does not expand this preview"),
            "{text}"
        );
        assert!(!text.contains("Would link"), "{text}");
    }
    for (target, scoped) in [
        ("shell/demo", "demo"),
        ("demo", "demo"),
        ("shell/demo/demo-run", "demo/demo-run"),
    ] {
        let direct = fixture.run_no_color(&["shell", "install", scoped, "--dry-run"]);
        let top = fixture.run_no_color(&["install", target, "--dry-run"]);
        assert!(
            direct.status.success() && top.status.success(),
            "{direct:?} {top:?}"
        );
        assert_eq!(top.stdout, direct.stdout, "{target}");
        assert_eq!(top.stderr, direct.stderr, "{target}");
    }
    let blocked = fixture.run_expect_code(&["shell", "install", "demo", "--yes"], 1);
    assert_stderr_contains(&blocked, "ownership conflict");
    assert_eq!(fs::read_to_string(&launcher).unwrap(), "foreign launcher\n");
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
    assert_eq!(fs::read(state.join("trust.toml")).unwrap(), trust);
    for path in [
        "installed/shell",
        "shell",
        "shell-manifest.toml",
        "shell-operation-journal.toml",
    ] {
        assert!(!state.join(path).exists(), "{path}");
    }
    assert!(!fixture.0.join("home/.zshrc").exists());
    assert!(!fixture.0.join("home/Documents/PowerShell").exists());
}

#[test]
fn preset_lint_text_counts_preserve_json_and_warning_exits() {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    fs::write(category.join("shine.toml"), "metadata_schema_version = 2\ndescription = 'Demo'\ndest = '~/.config/demo'\n[[files]]\nsource = 'config.txt'\n").unwrap();
    fs::write(category.join("config.txt"), "fixture\n").unwrap();
    for (missing, expected, exit) in [
        (false, "Summary: 1 category, 0 errors, 1 warning", 0),
        (true, "Summary: 0 categories, 1 error, 0 warnings", 1),
    ] {
        let path = if missing {
            fixture.0.join("missing")
        } else {
            category.clone()
        };
        for deny in [false, true] {
            let run = |json| {
                let mut command = fixture.command();
                command
                    .env("NO_COLOR", "1")
                    .args(["preset", "lint"])
                    .arg(&path);
                if deny {
                    command.arg("--deny-warnings");
                }
                if json {
                    command.args(["--format", "json"]);
                }
                command.output().unwrap()
            };
            let text = run(false);
            let json = run(true);
            let expected_exit = if deny { 1 } else { exit };
            assert_eq!(text.status.code(), Some(expected_exit), "{text:?}");
            assert_eq!(json.status.code(), text.status.code(), "{json:?}");
            assert!(text.stderr.is_empty() && json.stderr.is_empty());
            assert_stdout_contains(&text, expected);
            let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
            assert_eq!(
                report["summary"],
                if missing {
                    serde_json::json!({"categories": 0, "errors": 1, "warnings": 0})
                } else {
                    serde_json::json!({"categories": 1, "errors": 0, "warnings": 1})
                }
            );
        }
    }
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn preset_lint_summarizes_only_advisory_analysis_without_changing_json_or_exits() {
    let fixture = Fixture::new();
    let root = fixture.0.join("presets");
    let categories = [
        ("alpha", "alpha"),
        #[cfg(unix)]
        ("beta\nFORGED", "beta\\nFORGED"),
        #[cfg(windows)]
        ("beta", "beta"),
    ];
    let metadata = "metadata_schema_version=2\ndescription='Demo'\ndest='~/.demo'\n[permissions]\nschema_version=2\nopaque_code='unrestricted'\n[[files]]\nsource='first.txt'\ngenerator={script='generate.ts',runtime='bun',when_env='ENABLE',env=[{source='ENABLE',sensitivity='plain'}]}\n[[files]]\nsource='second.txt'\ngenerator={script='generate.ts',runtime='bun',when_env='ENABLE',env=[{source='ENABLE',sensitivity='plain'}]}\n";
    for (name, _) in categories {
        let category = root.join("app").join(name);
        fs::create_dir_all(&category).unwrap();
        fs::write(category.join("shine.toml"), metadata).unwrap();
        for source in ["first.txt", "second.txt"] {
            fs::write(category.join(source), "fallback").unwrap();
        }
    }
    for blocked in [false, true] {
        let code = format!(
            "localCall();\nlocalCall();\nlocalCall();\nlocalCall();\nfetch(url); fetch(url);\nBun.write(path, 'x'); Bun.write(path, 'x');\n{}",
            if blocked {
                "fetch('https://private.example/SECRET_LITERAL');\nfetch('https://private.example/SECRET_LITERAL');\n"
            } else {
                ""
            }
        );
        for (name, _) in categories {
            fs::write(root.join("app").join(name).join("generate.ts"), &code).unwrap();
        }
        let core_report = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(shine_core::runtime::lint_preset_path(
                &shine_core::runtime::RealHost,
                &fixture.0,
                &root,
            ));
        let expected = serde_json::to_value(&core_report).unwrap();
        for deny in [false, true] {
            let run = |format| {
                let mut command = fixture.command();
                command
                    .env("NO_COLOR", "1")
                    .args(["preset", "lint"])
                    .arg(&root)
                    .args(["--format", format]);
                if deny {
                    command.arg("--deny-warnings");
                }
                command.output().unwrap()
            };
            let text = run("text");
            let json = run("json");
            assert_eq!(
                text.status.code(),
                Some(i32::from(blocked || deny)),
                "{text:?}"
            );
            assert_eq!(json.status.code(), text.status.code());
            assert!(text.stderr.is_empty() && json.stderr.is_empty());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&json.stdout).unwrap(),
                expected
            );
            let text = String::from_utf8(text.stdout).unwrap();
            for (name, display) in categories {
                let target = format!("app/{name}");
                let count = core_report
                    .diagnostics
                    .iter()
                    .filter(|d| {
                        d.target.as_deref() == Some(&target)
                            && d.code == "code_analysis_call_unknown"
                    })
                    .count();
                assert!(count >= 8, "{core_report:?}");
                let target = format!("app/{display}");
                assert_eq!(text.matches(&format!("warning[code_analysis_call_unknown]: {target} · {count} diagnostics; example:")).count(), 1, "{text}");
                // The same code can describe distinct behavior classes. Keep both groups.
                assert_eq!(
                    text.matches(&format!("warning[code_analysis_dynamic_target]: {target}"))
                        .count(),
                    2,
                    "{text}"
                );
                assert_eq!(
                    fs::read_to_string(root.join("app").join(name).join("generate.ts")).unwrap(),
                    code
                );
            }
            let errors = core_report
                .diagnostics
                .iter()
                .filter(|d| d.code == "code_analysis_declaration_difference")
                .count();
            assert_eq!(
                text.matches("error[code_analysis_declaration_difference]")
                    .count(),
                errors,
                "{text}"
            );
            assert_eq!(errors > 0, blocked);
            assert!(text.contains("--format json"));
            assert!(text.contains(&format!(
                "Summary: 2 categories, {} errors, {} warnings",
                core_report.summary.errors, core_report.summary.warnings
            )));
            assert!(!text.contains("\nFORGED"));
            assert!(!text.contains("SECRET_LITERAL") && !text.contains("private.example"));
        }
    }
    assert!(!fixture.0.join("state").exists());
}

// Model a receipt created by 2.x. Sys 3 cannot install these files.
fn seed_legacy(f: &Fixture, id: &str, name: &str) {
    use shine_core::install::{backup_path, hash_content};
    use shine_core::runtime::{
        ManagedFileReceipt, SysItemStatus, SysRunEntry, SysRunManifest, SystemReceipt,
    };
    let state = f.0.join("state/sys-manifest.toml");
    let mut manifest = if state.exists() {
        SysRunManifest::parse(&fs::read(&state).unwrap()).unwrap()
    } else {
        SysRunManifest::default()
    };
    let destination = fs::canonicalize(f.0.join("home")).unwrap().join(name);
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    let backup = destination.exists().then(|| {
        let path = backup_path(&destination);
        fs::rename(&destination, &path).unwrap();
        path
    });
    fs::write(&destination, b"same bytes").unwrap();
    manifest.entries.push(SysRunEntry {
        os_id: if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(windows) {
            "windows"
        } else if std::path::Path::new("/etc/arch-release").exists() {
            "arch"
        } else {
            "ubuntu"
        }
        .into(),
        item_id: id.into(),
        label: id.into(),
        status: SysItemStatus::Updated,
        detail: String::new(),
        updated_at: "1".into(),
        managed: true,
        profile_enabled: false,
        receipt: Some(SystemReceipt::ManagedFile(ManagedFileReceipt {
            version: 1,
            destination,
            backup,
            content_hash: hash_content(b"same bytes"),
            privileged: false,
            restart_hint: None,
        })),
    });
    fs::write(state, toml::to_string(&manifest).unwrap()).unwrap();
}

fn sys_managed_fixture(second_target: &str, second_fields: &str) -> Fixture {
    let f = Fixture::with_cached_version();
    for os in ["macos", "windows", "ubuntu"] {
        let dir = f.0.join("state/presets/sys").join(os);
        fs::create_dir_all(&dir).unwrap();
        let mut meta = String::from("version=2\n");
        for (id, target, fields) in [
            ("one", "~/shared", ""),
            ("two", second_target, second_fields),
        ] {
            meta.push_str(&format!("[[items]]\nid='{id}'\nlabel='{id}'\nmode='managed'\ndriver='managed-file'\npermissions={{schema_version=1}}\n{fields}\n[items.config]\nsource='data'\ntarget='{target}'\n"));
        }
        fs::write(dir.join("shine.toml"), meta).unwrap();
        fs::write(dir.join("data"), b"same bytes").unwrap();
    }
    f
}

#[cfg(unix)]
#[test]
fn app_install_rejects_another_apps_parent_directory_alias_before_backup() {
    let f = Fixture::new();
    let home = f.0.join("home");
    fs::create_dir(home.join("real")).unwrap();
    std::os::unix::fs::symlink(home.join("real"), home.join("alias")).unwrap();
    write_app_fixture(&f, "one", "real", &["data"]);
    let two = write_app_fixture(&f, "two", "alias", &["data"]);
    fs::write(two.with_file_name("data"), b"second").unwrap();
    f.run_expect_code(&["install", "app/one", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    let rejected = f.run_expect_code(&["install", "app/two", "--yes"], 1);
    assert_stderr_contains(&rejected, "alias");
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert_eq!(fs::read(home.join("real/data")).unwrap(), b"managed");
    assert!(!home.join("real/data.shine.bak").exists());
}

#[test]
fn app_install_reserves_the_rollback_sibling_in_both_install_orders() {
    for (first, second) in [
        ("data", "data.shine.rollback"),
        ("data.shine.rollback", "data"),
    ] {
        let f = Fixture::new();
        write_app_fixture(&f, "one", "demo", &[first]);
        write_app_fixture(&f, "two", "demo", &[second]);
        f.run_expect_code(&["install", "app/one", "--yes"], 0);
        let manifest = f.0.join("state/app-manifest.toml");
        let before = fs::read(&manifest).unwrap();
        for flag in ["--dry-run", "--yes"] {
            let rejected = f.run_expect_code(&["install", "app/two", flag], 1);
            assert_stderr_contains(&rejected, "rollback");
        }
        assert_eq!(fs::read(manifest).unwrap(), before);
        assert!(!f.0.join("home/demo").join(second).exists());
        f.run_expect_code(&["uninstall", "app/one", "--yes"], 0);
    }
}

#[test]
fn app_and_sys_exclude_each_others_destinations_backups_and_rollbacks() {
    {
        for suffix in ["", ".shine.bak", ".shine.rollback"] {
            let app_name = format!("data{suffix}");
            let target = String::from("~/demo/data");
            let f = sys_managed_fixture(&target, "");
            let preset = write_app_fixture(&f, "demo", "demo", &[&app_name]);
            fs::write(preset.with_file_name(&app_name), b"same bytes").unwrap();
            let dir = f.0.join("home/demo");
            fs::create_dir_all(&dir).unwrap();
            let dest = dir.join("data");
            fs::write(&dest, b"original").unwrap();
            let app = ["install", "app/demo", "--yes"];
            seed_legacy(&f, "two", "demo/data");
            let state = f.0.join("state/sys-manifest.toml");
            let receipt = fs::read(&state).unwrap();
            let out = f.run_expect_code(&app, 1);
            assert_stderr_contains(&out, "overlapping");
            assert_eq!(fs::read(&state).unwrap(), receipt);
            assert_eq!(fs::read(&dest).unwrap(), b"same bytes");
            assert_eq!(fs::read(dir.join("data.shine.bak")).unwrap(), b"original");
            f.run_expect_code(&["sys", "disable", "two", "--yes"], 0);
            assert_eq!(fs::read(&dest).unwrap(), b"original");
        }
    }
}

#[test]
fn bootstrap_records_an_item_named_profile() {
    let f = Fixture::new();
    fs::write(f.0.join("home/installed"), b"yes").unwrap();
    for os in ["macos", "ubuntu", "windows"] {
        let dir = f.0.join("state/presets/sys").join(os);
        fs::create_dir_all(&dir).unwrap();
        let provider = if os == "windows" {
            "winget"
        } else {
            "homebrew"
        };
        fs::write(dir.join("shine.toml"),format!("version=2\n[[items]]\nid='profile'\nlabel='Named item'\npermissions={{schema_version=1}}\ndetect={{kind='path',path='$HOME/installed'}}\ninstall={{kind='package',provider='{provider}',package='unused'}}\n")).unwrap();
    }
    f.run_expect_code(&["sys", "bootstrap", "profile", "--yes"], 0);
    let receipt: shine_core::runtime::SysRunManifest =
        toml::from_str(&fs::read_to_string(f.0.join("state/sys-manifest.toml")).unwrap()).unwrap();
    assert_eq!(receipt.entries.len(), 1);
    assert_eq!(receipt.entries[0].item_id, "profile");
    assert_eq!(receipt.entries[0].label, "Named item");
}

#[test]
fn sys_uninstall_uses_recorded_file_after_required_inputs_or_mode_change() {
    for changed_mode in [false, true] {
        let f = sys_managed_fixture("~/second", "");
        let dest = f.0.join("home/shared");
        fs::write(&dest, b"original").unwrap();
        seed_legacy(&f, "one", "shared");
        for os in ["macos", "windows", "ubuntu"] {
            let meta = f.0.join("state/presets/sys").join(os).join("shine.toml");
            let data = if changed_mode {
                "version=2\n[[items]]\nid='one'\nlabel='One'\npermissions={schema_version=1}\ndetect={kind='path',path='~/shared'}\ninstall={kind='package',provider='homebrew',package='unused'}\n[[items.shell]]\nshells=['zsh','bash','powershell']\nphase='post'\npath='$HOME/bin'\n".to_owned()
            } else {
                fs::read_to_string(&meta).unwrap().replacen("permissions={schema_version=1}","required_env=['MISSING_INPUT']\npermissions={schema_version=1,environment=[{name='MISSING_INPUT',sensitivity='plain'}]}",1)
            };
            fs::write(meta, data).unwrap();
        }
        if changed_mode {
            let path = f.0.join("state/sys-manifest.toml");
            let receipt = fs::read(&path).unwrap();
            for args in [
                vec!["sys", "bootstrap", "one", "--dry-run"],
                vec!["sys", "bootstrap", "one", "--yes"],
                vec!["sys", "enable", "one", "--dry-run"],
                vec!["sys", "enable", "one", "--yes"],
            ] {
                let out = f.run_no_color(&args);
                assert!(!out.status.success());
                assert!(
                    String::from_utf8_lossy(&out.stderr).contains("shine sys disable"),
                    "{args:?}: {out:?}"
                );
                assert_eq!(fs::read(&path).unwrap(), receipt);
            }
        }
        f.run_expect_code(&["sys", "disable", "one", "--dry-run"], 0);
        assert_eq!(fs::read(&dest).unwrap(), b"same bytes");
        f.run_expect_code(&["sys", "disable", "one", "--yes"], 0);
        assert_eq!(fs::read(dest).unwrap(), b"original");
    }
}

fn sys_output_fixture() -> Fixture {
    sys_output_for_domain("test.invalid")
}

fn sys_output_for_domain(domain: &str) -> Fixture {
    let mut fixture = Fixture::new();
    fixture.0 = fs::canonicalize(&fixture.0).unwrap();
    let state = fixture.0.join("state");
    for os in ["macos", "ubuntu", "windows"] {
        let preset = state.join("presets/sys").join(os);
        fs::create_dir_all(&preset).unwrap();
        let provider = if os == "windows" {
            "winget"
        } else {
            "homebrew"
        };
        fs::write(preset.join("shine.toml"), format!(r#"version = 2
[[items]]
id = "--help"
label = "Bootstrap"
permissions = {{ schema_version = 1 }}
detect = {{ kind = "command", command = "if", version_args = ["two words", "it's", "$HOME", "a;b", "`literal`", "中文"] }}
install = {{ kind = "package", provider = "{provider}", package = "tool" }}
[[items]]
id = "--version"
label = "Managed\n\r\t\u001b[2J中文é"
mode = "managed"
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {{schema_version=1, administrator=true, environment=[{{name='DOMAIN',sensitivity='plain'}},{{name='SERVERS',sensitivity='plain'}}],system=[{{capability='split-dns',resource='private-domain'}}]}}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
[[items]]
id = "plain"
label = "Plain"
mode = "managed"
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {{schema_version=1, administrator=true, environment=[{{name='DOMAIN',sensitivity='plain'}},{{name='SERVERS',sensitivity='plain'}}],system=[{{capability='split-dns',resource='private-domain'}}]}}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
"#)).unwrap();
    }
    fs::write(
        state.join("config.toml"),
        format!("schema_version = 3\n[env]\nDOMAIN='{domain}'\nSERVERS='10.0.0.1'\n"),
    )
    .unwrap();
    fixture.cache_stable_version("state");
    fixture
}

async fn sys_shell_selection_fixture() -> (Fixture, String) {
    let fixture = sys_output_fixture();
    // Ordinary CLI setup ensures the bin directory even for list/preview commands.
    fs::create_dir_all(fixture.0.join("state/bin")).unwrap();
    let os = cli::sys::detect_os_id().await.unwrap();
    let preset = fixture.0.join("state/presets/sys").join(&os);
    fs::create_dir_all(&preset).unwrap();
    let provider = match os.as_str() {
        "windows" => "winget",
        "arch" => "pacman",
        "ubuntu" => "apt",
        _ => "homebrew",
    };
    let mut metadata = "version = 2\ndefault_profile = 'recommended'\n".to_string();
    for (id, shells) in [
        ("plain", ""),
        ("zsh-only", "['zsh']"),
        ("shared", "['bash', 'powershell']"),
    ] {
        metadata.push_str(&format!(
            "[[items]]\nid = '{id}'\nlabel = '{id}'\ndetect = {{ kind = 'path', path = '~/.present' }}\ninstall = {{ kind = 'package', provider = '{provider}', package = '{id}' }}\n"
        ));
        if !shells.is_empty() {
            metadata.push_str(&format!(
                "[[items.shell]]\nshells = {shells}\nphase = 'post'\npath = '$HOME/{id}/bin'\n"
            ));
        }
    }
    metadata.push_str("[[items]]\nid = 'managed'\nlabel = 'Managed retained'\nmode = 'managed'\ndriver = 'split-dns'\nrequires_admin = true\nrequired_env = ['DOMAIN', 'SERVERS']\npermissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}\n[items.config]\ndomain_env = 'DOMAIN'\nservers_env = 'SERVERS'\n[profiles.recommended]\nitems = ['shared', 'zsh-only', 'plain']\n[profiles.zsh]\nitems = ['zsh-only']\n");
    fs::write(preset.join("shine.toml"), metadata).unwrap();
    fs::write(fixture.0.join("home/.present"), "already installed\n").unwrap();
    for domain in ["app", "shell"] {
        fs::create_dir_all(fixture.0.join("state/presets").join(domain)).unwrap();
    }
    (fixture, os)
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_refresh_diff_and_upgrade_respect_account_attachment_and_private_lines() {
    let (f, os) = sys_shell_selection_fixture().await;
    let root = f.0.join("home");
    let rc = root.join(".zshrc");
    let profile = root.join(".shine/profile");
    let owner = profile.join("macos-sys.owner.json");
    let post = profile.join("macos-sys.post.sh");
    let meta = f.0.join("state/presets/sys").join(os).join("shine.toml");
    fs::write(&rc, "echo PERSONAL_CANARY\n").unwrap();
    let login = root.join(".zprofile");
    std::os::unix::fs::symlink(&rc, &login).unwrap();
    f.run_expect_code(&["sys", "bootstrap", "plain", "--yes"], 0);
    fs::remove_file(login).unwrap();
    assert!(!owner.exists() && !post.exists() && !root.join(".shine/sys-profile.lock").exists());
    f.run_expect_code(&["upgrade", "--yes"], 0);
    assert!(!owner.exists());
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    assert!(owner.is_file() && post.is_file());
    assert!(!profile.join("macos-sys.pre.sh").exists());
    let original = fs::read_to_string(&rc).unwrap();
    fs::write(&rc, format!("{original}echo SECOND_CANARY\n")).unwrap();
    fs::write(
        &meta,
        fs::read_to_string(&meta)
            .unwrap()
            .replace("zsh-only/bin", "updated/bin"),
    )
    .unwrap();
    for args in [
        &["update", "--diff"][..],
        &["sys", "refresh", "--diff", "--skip-admin"],
    ] {
        let before = upgrade_tree_state(&root);
        let out = f.run_expect_code(args, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("updated/bin")
                && text.contains("move managed block")
                && !text.contains("CANARY"),
            "{text}"
        );
        assert_eq!(before, upgrade_tree_state(&root));
    }
    f.run_expect_code(&["upgrade", "--yes"], 0);
    assert!(fs::read_to_string(&post).unwrap().contains("updated/bin"));
    fs::write(&post, "export API_KEY=PRIVATE_CANARY\n").unwrap();
    for args in [
        &["update", "--diff"][..],
        &["sys", "refresh", "--diff", "--dry-run"],
    ] {
        let out = f.run_expect_code(args, 0);
        let output = String::from_utf8_lossy(&out.stdout);
        assert!(
            output.contains("Content hidden") && !output.contains("CANARY"),
            "{output}"
        );
    }
    fs::remove_file(&post).unwrap();
    let update = f.run_expect_code(&["update"], 0);
    assert!(String::from_utf8_lossy(&update.stdout).contains("Sys Shell"));
    f.run_expect_code(&["upgrade", "--yes", "--skip-admin"], 0);
    assert!(post.is_file());
    let receipt = f.0.join("state/sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    f.run_expect_code(&["sys", "detach", "--yes"], 0);
    assert!(!owner.exists() && !post.exists());
    assert!(fs::read_to_string(&rc).unwrap().contains("PERSONAL_CANARY"));
    f.run_expect_code(&["update", "--diff"], 0);
    f.run_expect_code(&["upgrade", "--yes"], 0);
    assert!(!owner.exists() && !post.exists());
    assert_eq!(before, fs::read(&receipt).unwrap());
    let diff = f.run_expect_code(&["sys", "refresh", "--diff"], 0);
    assert!(String::from_utf8_lossy(&diff.stdout).contains("updated/bin"));
    assert!(!owner.exists());
    f.run_expect_code(&["sys", "refresh", "--yes"], 0);
    assert!(owner.exists() && post.exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_schema_three_migration_preserves_originals_and_conflict_copies_once() {
    use std::os::unix::fs::PermissionsExt;
    for (schema, base) in [
        (1, None),
        (2, None),
        (2, Some("original\r\n")),
        (2, Some("custom\r\n")),
    ] {
        let (f, _) = sys_shell_selection_fixture().await;
        f.init_migration_files();
        f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
        let dir = f.0.join("home/.shine/profile");
        let active = dir.join("macos-sys.post.sh");
        let baseline = dir.join("macos-sys.post.base.sh");
        if let Some(base) = base {
            fs::write(&baseline, base).unwrap();
        }
        let old = b"custom\n";
        let occupied = dir.join(format!(
            "macos-sys.post.sh.bak.{}.0",
            shine_core::digest::sha256_hex(old)
        ));
        fs::write(&occupied, b"earlier backup").unwrap();
        fs::write(&active, old).unwrap();
        fs::set_permissions(&active, fs::Permissions::from_mode(0o600)).unwrap();
        let conflict = dir.join("macos-sys.post.merge.sh");
        fs::write(&conflict, b"conflict").unwrap();
        let config = f.0.join("state/config.toml");
        fs::write(&config, format!("schema_version={schema}\n")).unwrap();
        f.run_expect_code(&["sys", "refresh", "--yes"], 1);
        let before = upgrade_tree_state(&dir);
        f.run_expect_code(&["state", "migrate", "--dry-run"], 0);
        assert_eq!(before, upgrade_tree_state(&dir));
        let out = f.run_expect_code(&["state", "migrate", "--yes"], 0);
        let expected = base != Some("custom\r\n");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).contains("no longer active"),
            expected
        );
        let saved = occupied.with_extension("1");
        assert_eq!(saved.exists(), expected);
        if expected {
            assert_eq!(fs::read(&saved).unwrap(), old);
            assert_eq!(
                fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(fs::read(&occupied).unwrap(), b"earlier backup");
        assert_eq!(fs::read(&conflict).unwrap(), b"conflict");
        assert!(
            fs::read_to_string(&active)
                .unwrap()
                .contains("zsh-only/bin")
                && !baseline.exists()
        );
        assert_eq!(
            fs::read_to_string(config)
                .unwrap()
                .parse::<toml::Table>()
                .unwrap()["schema_version"]
                .as_integer(),
            Some(3)
        );
        let after = upgrade_tree_state(&dir);
        f.run_expect_code(&["state", "migrate"], 0);
        assert_eq!(after, upgrade_tree_state(&dir));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sys_retired_driver_is_never_delivered_and_other_domains_can_upgrade() {
    let f = sys_managed_fixture("~/second", "requires_admin=true");
    let dir = f.0.join("state/presets/sys/macos");
    fs::remove_file(dir.join("data")).unwrap();
    let metadata = dir.join("shine.toml");
    let mut text = fs::read_to_string(&metadata).unwrap().replace(
        "source='data'",
        "source='../PRIVATE'\ntransforms=['unknown']",
    );
    text.push_str("\n[[items]]\nid='tool'\nlabel='Tool'\ndetect={kind='path',path='~/shared'}\ninstall={kind='package',provider='homebrew',package='unused'}\n");
    fs::write(&metadata, text).unwrap();
    for args in [
        &["sys", "enable", "two", "--dry-run"][..],
        &["sys", "enable", "two", "--yes"],
        &["upgrade", "sys/two", "--skip-admin", "--yes"],
        &["sys", "info", "two"],
    ] {
        let out = f.run_expect_code(args, 1);
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(
            msg.contains("managed-file")
                && msg.contains("3.0")
                && msg.contains("two")
                && msg.contains("shine.toml")
                && msg.contains("App"),
            "{out:?}"
        );
    }
    seed_legacy(&f, "one", "shared");
    fs::write(f.0.join("home/shared"), "_auth=SECRET_SENTINEL").unwrap();
    f.run_expect_code(&["sys", "bootstrap", "tool", "--yes"], 0);
    let receipt = f.0.join("state/sys-manifest.toml");
    let saved = fs::read(&receipt).unwrap();
    let app = write_app_fixture(&f, "notes", "notes", &["data"]);
    f.run_expect_code(&["install", "app/notes", "--yes"], 0);
    fs::write(app.with_file_name("data"), "changed notes").unwrap();
    for args in [
        &["sys", "list"][..],
        &["sys", "info", "one", "--diff"],
        &["info", "sys/one", "--diff"],
        &["update", "--diff"],
        &["sys", "refresh", "--diff"],
        &["sys", "refresh", "--yes"],
        &["upgrade", "--skip-admin", "--yes"],
        &["upgrade", "--yes"],
    ] {
        let out = f.run_expect_code(args, 0);
        let msg = combined_output(&out);
        assert!(
            msg.contains("managed-file")
                && !msg.contains("SECRET_SENTINEL")
                && !msg.contains("shine sys enable one"),
            "{args:?}: {msg}"
        );
        if args[0] == "upgrade" {
            assert_occurrences(&msg, "Sys managed-file was removed", 1);
        }
        if args.contains(&"info") {
            assert!(
                msg.contains("User modified") && msg.contains("shared"),
                "{msg}"
            );
        }
        assert_eq!(fs::read(&receipt).unwrap(), saved);
        assert_eq!(
            fs::read(f.0.join("home/shared")).unwrap(),
            b"_auth=SECRET_SENTINEL"
        );
        assert!(!f.0.join("home/second").exists());
    }
    assert_eq!(
        fs::read(f.0.join("home/notes/data")).unwrap(),
        b"changed notes"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_ownerless_loader_cannot_be_reclaimed_by_refresh_or_migration() {
    let (f, _) = sys_shell_selection_fixture().await;
    f.init_migration_files();
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    let profile = f.0.join("home/.shine/profile");
    fs::remove_file(profile.join("macos-sys.post.sh")).unwrap();
    fs::remove_file(profile.join("macos-sys.owner.json")).unwrap();
    let before = upgrade_tree_state(&f.0.join("home"));
    f.run_expect_code(&["sys", "refresh", "--yes"], 1);
    let out = f.run_expect_code(&["update", "--diff"], 1);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Nothing to update"));
    fs::write(f.0.join("state/config.toml"), "schema_version=2\n").unwrap();
    f.run_expect_code(&["state", "migrate", "--yes"], 1);
    assert_eq!(before, upgrade_tree_state(&f.0.join("home")));
}

#[cfg(target_os = "macos")]
fn fail_sys_write(f: &Fixture, file: &std::path::Path, args: &[&str]) -> Output {
    let flag = |value: &str| {
        Command::new("/usr/bin/chflags")
            .arg(value)
            .arg(file)
            .status()
            .unwrap()
            .success()
    };
    assert!(flag("uchg"));
    let out = f.command().args(args).output();
    assert!(flag("nouchg"));
    let out = out.unwrap();
    assert!(!out.status.success(), "{out:?}");
    out
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_detach_retains_ownership_across_interrupted_cleanup_and_linked_login() {
    for file in [
        ".zshrc",
        ".shine/profile/macos-sys.post.sh",
        ".shine/profile/macos-sys.owner.json",
    ] {
        let (f, _) = sys_shell_selection_fixture().await;
        let home = f.0.join("home");
        let login = home.join(".zprofile");
        let owner = home.join(".shine/profile/macos-sys.owner.json");
        f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
        let receipt = fs::read(f.0.join("state/sys-manifest.toml")).unwrap();
        fail_sys_write(&f, &home.join(file), &["sys", "detach", "--yes"]);
        assert!(owner.is_file());
        std::os::unix::fs::symlink(home.join(".zshrc"), &login).unwrap();
        f.run_expect_code(&["sys", "detach", "--yes"], 1);
        assert!(owner.is_file());
        fs::remove_file(login).unwrap();
        f.run_expect_code(&["sys", "detach", "--yes"], 0);
        assert!(!owner.exists() && !home.join(".shine/profile/macos-sys.post.sh").exists());
        assert_eq!(
            fs::read(f.0.join("state/sys-manifest.toml")).unwrap(),
            receipt
        );
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_detach_missing_local_owner_never_creates_the_runtime() {
    let (f, _) = sys_shell_selection_fixture().await;
    let state = f.0.join("state");
    let home = f.0.join("home");
    let owner = home.join(".shine/profile/macos-sys.owner.json");
    let old = home.join("old-runtime");
    fs::rename(&state, &old).unwrap();
    let run = |args: &[&str]| {
        f.command()
            .env("SHINE_CONFIG_DIR", &old)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["sys", "enable", "zsh-only", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    f.run_expect_code(&["sys", "detach", "--yes"], 1);
    assert!(owner.is_file());
    fs::rename(&old, &state).unwrap();
    let out = run(&["sys", "detach", "--dry-run"]);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Missing"),
        "{out:?}"
    );
    assert!(owner.is_file() && !old.exists());
    assert!(!run(&["sys", "detach"]).status.success());
    assert!(owner.is_file() && !old.exists());
    let out = run(&["sys", "detach", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!owner.exists() && !old.exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_schema_three_retries_without_losing_or_duplicating_backups() {
    for file in [
        "home/.shine/profile/macos-sys.post.sh",
        "home/.zshrc",
        "home/.shine/profile/macos-sys.post.base.sh",
        "state/config.toml",
    ] {
        let (f, _) = sys_shell_selection_fixture().await;
        f.init_migration_files();
        f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
        let dir = f.0.join("home/.shine/profile");
        let active = dir.join("macos-sys.post.sh");
        let config = f.0.join("state/config.toml");
        fs::write(&config, "schema_version=2\n").unwrap();
        fs::write(&active, b"original personal bytes").unwrap();
        fs::write(dir.join("macos-sys.post.base.sh"), b"baseline").unwrap();
        fs::write(f.0.join("home/.zshrc"), b"personal\n").unwrap();
        let writer = dir.join("macos-login-sys.owner.json");
        fs::write(&writer, serde_json::to_vec(&f.0.join("foreign")).unwrap()).unwrap();
        f.run_expect_code(&["state", "migrate", "--yes"], 1);
        assert_eq!(fs::read(&active).unwrap(), b"original personal bytes");
        fs::copy(dir.join("macos-sys.owner.json"), &writer).unwrap();
        let failure = fail_sys_write(&f, &f.0.join(file), &["state", "migrate", "--yes"]);
        assert_stdout_contains(&failure, "macos-sys.post.sh.bak.");
        assert!(fs::read_to_string(&config).unwrap().contains("=2"));
        f.run_expect_code(&["state", "migrate", "--yes"], 0);
        let backups: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".bak."))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read(backups[0].path()).unwrap(),
            b"original personal bytes"
        );
        assert!(!writer.exists());
        assert!(
            fs::read_to_string(&active)
                .unwrap()
                .contains("zsh-only/bin")
        );
    }
}

fn write_sys_query_records(fixture: &Fixture, records: &[(&str, &str, bool)]) {
    let mut manifest = shine_core::runtime::SysRunManifest::default();
    for &(os, id, managed) in records {
        manifest.entries.push(shine_core::runtime::SysRunEntry {
            os_id: os.into(),
            item_id: id.into(),
            label: id.into(),
            status: shine_core::runtime::SysItemStatus::Installed,
            detail: "recorded detail".into(),
            updated_at: "fixture".into(),
            managed,
            profile_enabled: true,
            receipt: None,
        });
    }
    fs::write(
        fixture.0.join("state/sys-manifest.toml"),
        toml::to_string(&manifest).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn sys_query_only_full_catalog_parses_foreign_manifests() {
    let (fixture, _) = sys_shell_selection_fixture().await;
    let foreign = fixture.0.join("state/presets/sys/foreign-os");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("shine.toml"), "version = [").unwrap();
    for args in [
        &["sys", "list"][..],
        &["list", "--available", "sys"],
        &["list", "--available"],
        &["sys", "info", "managed"],
        &["info", "sys/managed"],
    ] {
        let out = fixture.run_expect_code(args, 0);
        assert_stdout_contains(&out, "Managed retained");
    }
    let out = fixture.run_expect_code(&["sys", "list", "--all"], 1);
    assert_stderr_contains(&out, "TOML parse error");
}

#[tokio::test]
async fn sys_query_status_reads_records_after_project_preset_moves() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    fs::write(
        fixture.0.join("shine.config.toml"),
        "presets_dir='state/presets'\n",
    )
    .unwrap();
    write_sys_query_records(&fixture, &[(&os, "retired", true)]);
    let expected = fixture.run_expect_code(&["sys", "list"], 0).stdout;
    assert!(String::from_utf8_lossy(&expected).contains("retired"));
    fs::rename(fixture.0.join("state/presets"), fixture.0.join("moved")).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    let moved = fixture.run_expect_code(&["sys", "list"], 0);
    assert!(String::from_utf8_lossy(&moved.stdout).contains("retired"));
    assert_eq!(upgrade_tree_state(&fixture.0), before);
    fs::write(
        fixture.0.join("state/sys-manifest.toml"),
        "schema_version=999\n",
    )
    .unwrap();
    let err = fixture.run_expect_code(&["sys", "list"], 1).stderr;
    assert!(String::from_utf8_lossy(&err).contains("schema version 999"));
}

#[tokio::test]
async fn sys_query_completion_matches_current_os_and_subcommand() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let foreign = fixture.0.join("state/presets/sys/foreign-os");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("shine.toml"), "version=2\n[[items]]\nid='foreign-only'\nlabel='foreign'\nmode='managed'\ndriver = 'split-dns'\nrequires_admin = true\nrequired_env = ['DOMAIN', 'SERVERS']\npermissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}\n[items.config]\ndomain_env = 'DOMAIN'\nservers_env = 'SERVERS'\n").unwrap();
    write_sys_query_records(
        &fixture,
        &[
            (&os, "retired", true),
            (&os, "old-profile", false),
            ("foreign-os", "foreign-record", true),
        ],
    );
    let before = upgrade_tree_state(&fixture.0);
    for (args, expected) in [
        (
            &["sys", "info", ""][..],
            vec![
                "managed",
                "old-profile",
                "plain",
                "retired",
                "shared",
                "zsh-only",
            ],
        ),
        (
            &["sys", "bootstrap", ""],
            vec!["plain", "shared", "zsh-only"],
        ),
        (
            &["sys", "bootstrap", "--item", ""],
            vec!["plain", "shared", "zsh-only"],
        ),
        (
            &["sys", "enable", ""],
            vec!["managed", "shared", "zsh-only"],
        ),
        (
            &["sys", "disable", ""],
            vec!["old-profile", "retired", "shared", "zsh-only"],
        ),
        (
            &["info", "sys/"],
            vec![
                "sys/managed",
                "sys/old-profile",
                "sys/plain",
                "sys/retired",
                "sys/shared",
                "sys/zsh-only",
            ],
        ),
        (&["upgrade", "sys/"], vec![]),
    ] {
        let mut names = complete_words(&fixture, args);
        names.retain(|name| !name.starts_with('-'));
        names.sort();
        assert_eq!(names, expected, "{args:?}");
    }
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[tokio::test]
async fn sys_upgrade_rejects_uninstalled_unknown_and_bootstrap_targets_without_writes() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let before = upgrade_tree_state(&fixture.0);
    for (args, reason) in [
        (
            &["upgrade", "sys/managed", "--yes"][..],
            "shine sys enable managed",
        ),
        (&["upgrade", "sys/managed"], "shine sys enable managed"),
        (&["upgrade", "sys/unknown", "--yes"], "unknown sys item"),
        (&["upgrade", "sys/plain", "--yes"], "bootstrap"),
    ] {
        let out = fixture.run_expect_code(args, 1);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{args:?} {out:?}"
        );
        assert_eq!(upgrade_tree_state(&fixture.0), before, "{args:?}");
    }
    write_app_fixture(&fixture, "sys", "app", &["other"]);
    fixture.run_expect_code(&["app", "install", "sys", "--yes"], 0);
    write_sys_query_records(
        &fixture,
        &[
            ("other", "managed", true),
            (&os, "managed", false),
            (&os, "retired", true),
        ],
    );
    let before = upgrade_tree_state(&fixture.0);
    let out = fixture.run_expect_code(&["upgrade", "sys/retired", "--yes"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("preset missing"));
    let out = fixture.run_expect_code(&["upgrade", "sys/managed", "--yes"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("shine sys disable -- managed"));
    assert_eq!(
        complete_words(&fixture, &["upgrade", "app/sys/"]),
        ["app/sys/other"]
    );
    assert!(complete_words(&fixture, &["upgrade", "sys/"]).is_empty());
    assert_eq!(upgrade_tree_state(&fixture.0), before);

    let metadata = fixture
        .0
        .join("state/presets/sys")
        .join(&os)
        .join("shine.toml");
    let preset = fs::read_to_string(&metadata)
        .unwrap()
        .replace("id = 'managed'", "id = '-custom'");
    fs::write(metadata, preset).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    let out = fixture.run_expect_code(&["upgrade", "sys/-custom", "--yes"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("shine sys enable -- -custom"));
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[cfg(unix)]
#[test]
fn sys_legacy_removal_observes_private_app_claims_without_creating_a_key() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = sys_managed_fixture("~/second", "");
    f.0 = f.0.canonicalize().unwrap();
    seed_legacy(&f, "one", "shared");
    let home = f.0.join("home");
    let state = f.0.join("state");
    let store = state.join("app-secret-manifest.json");
    let receipt = state.join("sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    for (name, code) in [("shared", 1), ("unrelated", 0)] {
        let data = serde_json::json!({"version":2,"entries":[{
            "category":"demo","source":"private.age","target":home.join(name),
            "source_version":"v1","fingerprint":"fixture","permissions":{"mode":0o600}
        }]})
        .to_string();
        fs::write(&store, &data).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        let info = f.run_expect_code(&["sys", "info", "one", "--diff"], 0);
        assert_eq!(
            String::from_utf8_lossy(&info.stdout).contains("Can remove the managed file"),
            code == 0
        );
        for flag in ["--dry-run", "--yes"] {
            f.run_expect_code(&["sys", "disable", "one", flag], code);
            if code != 0 || flag == "--dry-run" {
                assert_eq!(fs::read(home.join("shared")).unwrap(), b"same bytes");
                assert_eq!(fs::read(&receipt).unwrap(), before);
            }
            assert_eq!(fs::read_to_string(&store).unwrap(), data);
            assert!(!state.join("app-secret-fingerprint.key").exists());
        }
    }
    assert!(!home.join("shared").exists());
}

#[tokio::test]
async fn sys_legacy_receipt_wins_over_reused_dns_id_and_invalid_or_missing_preset() {
    for source in ["invalid", "missing", "file"] {
        let (f, os) = sys_shell_selection_fixture().await;
        seed_legacy(&f, "managed", "shared");
        let dir = f.0.join("state/presets/sys").join(os);
        let file = f.0.join("home/shared");
        for args in [
            &["sys", "enable", "managed", "--dry-run"][..],
            &["upgrade", "sys/managed", "--skip-admin", "--yes"],
        ] {
            f.run_expect_code(args, 1);
        }
        if source == "invalid" {
            fs::write(dir.join("shine.toml"), "bad=[").unwrap()
        } else {
            fs::remove_dir_all(dir).unwrap();
        }
        f.run_expect_code(&["sys", "list"], 0);
        if source == "file" {
            let root = f.0.join("state/presets");
            fs::rename(&root, f.0.join("old-tree")).unwrap();
            fs::write(root, b"no longer a directory").unwrap();
            f.run_expect_code(&["sys", "enable", "plain", "--dry-run"], 1);
        }
        f.run_expect_code(&["sys", "info", "managed", "--diff"], 0);
        f.run_expect_code(&["info", "sys/managed", "--diff"], 0);

        f.run_expect_code(&["sys", "disable", "managed", "--dry-run"], 0);
        assert!(file.exists());
        f.run_expect_code(&["sys", "disable", "managed", "--yes"], 0);
        assert!(!file.exists());
    }
}

#[tokio::test]
async fn sys_shell_selection_filters_all_available_list_routes_but_keeps_full_lookup() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    write_sys_query_records(&fixture, &[(&os, "zsh-only", false)]);
    let before = upgrade_tree_state(&fixture.0);
    for args in [
        vec!["sys", "list"],
        vec!["list", "--available", "sys"],
        vec!["list", "--available"],
        vec!["sys", "list", "--all"],
        vec!["sys", "info", "zsh-only"],
        vec!["info", "sys/zsh-only"],
        vec!["sys", "list"],
    ] {
        let out = fixture
            .command()
            .env("SHELL", "/bin/bash")
            .env("NO_COLOR", "1")
            .args(&args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let filtered = args == ["sys", "list"] || args.contains(&"--available");
        assert_eq!(text.contains("zsh-only"), !filtered, "{args:?}: {text}");
        if filtered {
            for expected in ["plain", "shared", "Managed retained"] {
                assert!(text.contains(expected), "{args:?}: {text}");
            }
        }
        if args.contains(&"--all") {
            let recorded = text
                .lines()
                .find(|line| line.trim_start().starts_with("zsh-only "))
                .unwrap();
            assert!(recorded.ends_with("zsh-only"), "{recorded}");
            assert!(text.contains("Shell integration: zsh"), "{text}");
            assert!(
                text.contains("unrestricted (no integration declared)"),
                "{text}"
            );
        }
        if args.contains(&"info") {
            assert!(
                text.contains("excluded from automatic selection; explicit installation allowed"),
                "{text}"
            );
        }
    }
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_recover_suggests_init_only_after_successful_profile_rollback() {
    for (args, profile) in [
        (&["enable", "zsh-only"][..], true),
        (&["disable", "managed"][..], false),
    ] {
        let (fixture, os) = sys_shell_selection_fixture().await;
        write_sys_query_records(&fixture, &[(&os, "plain", false)]);
        if !profile {
            seed_legacy(&fixture, "managed", "legacy");
        }
        // Fail the receipt replacement after publication, then unlock before assertions.
        let receipt = fixture.0.join("state/sys-manifest.toml");
        let flag = |value: &str| {
            Command::new("/usr/bin/chflags")
                .arg(value)
                .arg(&receipt)
                .status()
                .unwrap()
                .success()
        };
        assert!(flag("uchg"));
        let interrupted = fixture
            .command()
            .arg("sys")
            .args(args)
            .arg("--yes")
            .output();
        assert!(flag("nouchg"));
        let interrupted = interrupted.unwrap();
        assert_stderr_contains(&interrupted, "failed to write sys manifest");
        let denied = fixture.run_expect_code(&["sys", "recover"], 1);
        assert!(!String::from_utf8_lossy(&denied.stderr).contains("shine sys refresh"));
        let recovered = fixture.run_expect_code(&["sys", "recover", "--yes"], 0);
        let err = String::from_utf8(recovered.stderr).unwrap();
        assert_eq!(
            err.matches("shine sys refresh --dry-run").count(),
            usize::from(profile),
            "{err}"
        );
        assert!(!String::from_utf8_lossy(&recovered.stdout).contains("shine sys refresh"));
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_profile_writers_reject_macos_bash_before_effects_but_keep_unrecorded_disable() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let run = |args: &[&str], mode: &str| {
        fixture
            .command()
            .env("SHELL", "/bin/bash")
            .env("NO_COLOR", "1")
            .arg("sys")
            .args(args)
            .arg(mode)
            .output()
            .unwrap()
    };
    for mode in ["--dry-run", "--yes"] {
        let out = run(&["disable", "shared"], mode);
        assert!(out.status.success(), "{out:?}");
        assert!(!fixture.0.join("home/.zshrc").exists());
        assert!(
            !fixture
                .0
                .join("home/.shine/profile/macos-sys.pre.sh")
                .exists()
        );
        assert!(!fixture.0.join("state/sys-manifest.toml").exists());
    }
    write_sys_query_records(&fixture, &[(&os, "shared", false)]);
    let before = upgrade_tree_state(&fixture.0);
    for args in [
        &["bootstrap", "--item", "shared"][..],
        &["bootstrap", "--preset", "recommended"],
        &["refresh"],
    ] {
        for mode in ["--dry-run", "--yes"] {
            let out = run(args, mode);
            assert!(!out.status.success(), "{args:?} {mode}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("macos/bash"),
                "{args:?}: {out:?}"
            );
            assert!(
                !String::from_utf8_lossy(&out.stdout).contains("Explicit installation continues"),
                "{args:?}: {out:?}"
            );
            assert_eq!(upgrade_tree_state(&fixture.0), before);
        }
    }
    for args in [
        &["enable", "zsh-only"][..],
        &["disable", "shared"],
        &["bootstrap", "--item", "zsh-only"],
    ] {
        let out = run(args, "--dry-run");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(upgrade_tree_state(&fixture.0), before);
    }
}

#[tokio::test]
async fn sys_shell_selection_preview_and_approved_execution_keep_items_order_and_source() {
    let (shell, matching, excluded) = if cfg!(target_os = "macos") {
        ("zsh", "zsh-only", "shared")
    } else if cfg!(windows) {
        ("powershell", "shared", "zsh-only")
    } else {
        ("bash", "shared", "zsh-only")
    };
    for (args, source, selected) in [
        (
            vec![],
            "default profile `recommended`",
            vec![matching, "plain"],
        ),
        (
            vec!["--preset", "recommended"],
            "profile `recommended`",
            vec![matching, "plain"],
        ),
        (
            vec![excluded, "plain", excluded],
            "explicit items",
            vec![excluded, "plain"],
        ),
        (
            vec!["--item", excluded, "--item", "plain"],
            "explicit items",
            vec![excluded, "plain"],
        ),
    ] {
        let (fixture, _) = sys_shell_selection_fixture().await;
        for dry_run in [true, false] {
            let mut command = fixture.command();
            command
                .env("SHELL", shell)
                .env("NO_COLOR", "1")
                .args(["sys", "bootstrap"])
                .args(&args)
                .arg(if dry_run { "--dry-run" } else { "--yes" });
            let out = command.output().unwrap();
            assert!(out.status.success(), "{args:?}/{dry_run}: {out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(text.contains(&format!("Selection: {source}")), "{text}");
            assert!(text.contains(&selected.join(", ")), "{text}");
            assert_eq!(
                text.contains(&format!("Explicitly selected {excluded} without a declared shell integration for {shell}.")),
                source == "explicit items",
                "{text}"
            );
            let receipt = fixture.0.join("state/sys-manifest.toml");
            if dry_run {
                assert!(!receipt.exists());
            } else {
                let receipt: shine_core::runtime::SysRunManifest =
                    toml::from_str(&fs::read_to_string(receipt).unwrap()).unwrap();
                assert_eq!(
                    receipt
                        .entries
                        .iter()
                        .map(|e| e.item_id.as_str())
                        .collect::<Vec<_>>(),
                    selected
                );
                assert!(
                    receipt
                        .entries
                        .iter()
                        .all(|e| e.status == shine_core::runtime::SysItemStatus::AlreadyInstalled)
                );
            }
        }
    }
}

#[tokio::test]
async fn sys_shell_selection_empty_batch_does_not_write_or_mask_invalid_selection() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let before = upgrade_tree_state(&fixture.0);
    for dry_run in [true, false] {
        let out = fixture
            .command()
            .env("SHELL", "/bin/bash")
            .env("NO_COLOR", "1")
            .args(["sys", "bootstrap", "--preset", "zsh"])
            .arg(if dry_run { "--dry-run" } else { "--yes" })
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("profile `zsh`"), "{text}");
        assert!(
            text.contains(if dry_run {
                "Items: (none)"
            } else {
                "No sys bootstrap items selected"
            }),
            "{text}"
        );
        assert_eq!(upgrade_tree_state(&fixture.0), before);
    }
    let path = fixture
        .0
        .join("state/presets/sys")
        .join(os)
        .join("shine.toml");
    let mut metadata: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    metadata.remove("default_profile");
    metadata
        .get_mut("items")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .retain(|item| item["id"].as_str() == Some("zsh-only"));
    metadata
        .get_mut("profiles")
        .unwrap()
        .as_table_mut()
        .unwrap()
        .remove("recommended");
    fs::write(&path, toml::to_string(&metadata).unwrap()).unwrap();
    for (args, error) in [
        (vec![], "requires `default_profile`"),
        (vec!["--preset", "missing"], "unknown sys bootstrap profile"),
        (vec!["missing"], "unknown sys bootstrap item"),
    ] {
        for mode in ["--dry-run", "--yes"] {
            let out = fixture
                .command()
                .env("SHELL", "/bin/bash")
                .env("NO_COLOR", "1")
                .args(["sys", "bootstrap", mode])
                .args(&args)
                .output()
                .unwrap();
            assert!(!out.status.success(), "{args:?}: {out:?}");
            assert_stderr_contains(&out, error);
        }
    }
    assert!(!fixture.0.join("state/sys-manifest.toml").exists());
}

#[tokio::test]
async fn sys_shell_selection_empty_source_encodes_profile_controls() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let path = fixture
        .0
        .join("state/presets/sys")
        .join(os)
        .join("shine.toml");
    let mut metadata: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let name = "profile\nFORGED=source\r\t\u{1b}";
    let profiles = metadata
        .get_mut("profiles")
        .unwrap()
        .as_table_mut()
        .unwrap();
    let profile = profiles.remove("zsh").unwrap();
    profiles.insert(name.into(), profile);
    metadata.insert("default_profile".into(), toml::Value::String(name.into()));
    fs::write(path, toml::to_string(&metadata).unwrap()).unwrap();
    let before = upgrade_tree_state(&fixture.0);
    for explicit in [false, true] {
        for mode in ["--dry-run", "--yes"] {
            let mut command = fixture.command();
            command
                .env("SHELL", "/bin/bash")
                .env("NO_COLOR", "1")
                .args(["sys", "bootstrap", mode]);
            if explicit {
                command.args(["--preset", name]);
            }
            let out = command.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED=")),
                "{text:?}"
            );
            assert!(
                text.contains(r"profile\nFORGED=source\r\t\u{1b}"),
                "{text:?}"
            );
            assert_eq!(upgrade_tree_state(&fixture.0), before);
        }
    }
}

#[tokio::test]
async fn sys_info_encodes_recorded_detail_preserving_failed_status_and_bytes() {
    let fixture = sys_output_fixture();
    let state = fixture.0.join("state");
    let os = cli::sys::detect_os_id().await.unwrap();
    let mut manifest = shine_core::runtime::SysRunManifest::default();
    manifest.entries.push(shine_core::runtime::SysRunEntry {
        os_id: os,
        item_id: "--help".into(),
        label: "Bootstrap".into(),
        status: shine_core::runtime::SysItemStatus::Failed,
        detail: "detail\nFORGED=status\r\t\u{1b}\\literal中文".into(),
        updated_at: "fixture".into(),
        managed: false,
        profile_enabled: false,
        receipt: None,
    });
    let original = toml::to_string(&manifest).unwrap();
    fs::write(state.join("sys-manifest.toml"), &original).unwrap();
    let output = fixture.run_expect_code(&["sys", "info", "--", "--help"], 0);
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Last Status    failed"), "{text:?}");
    assert!(
        text.contains("Status detail  detail\\nFORGED=status\\r\\t\\u{1b}\\literal中文"),
        "{text:?}"
    );
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert_eq!(
        fs::read_to_string(state.join("sys-manifest.toml")).unwrap(),
        original
    );
}

#[test]
fn sys_catalog_descriptions_encode_controls_without_changing_query_state() {
    let fixture = sys_output_fixture();
    let description = "DETAIL\nFORGED=description\r\t\u{1b}[31m\\literal中文";
    let encoded = "DETAIL\\nFORGED=description\\r\\t\\u{1b}[31m\\literal中文";
    let mut sources = Vec::new();
    for os in ["macos", "ubuntu", "windows"] {
        let path = fixture
            .0
            .join("state/presets/sys")
            .join(os)
            .join("shine.toml");
        let mut manifest: toml::Table =
            toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        manifest.insert(
            "description".into(),
            toml::Value::String(description.into()),
        );
        for item in manifest["items"].as_array_mut().unwrap() {
            item.as_table_mut().unwrap().insert(
                "description".into(),
                toml::Value::String(description.into()),
            );
        }
        let bytes = toml::to_string(&manifest).unwrap().into_bytes();
        fs::write(&path, &bytes).unwrap();
        sources.push((path, bytes));
    }
    for path in ["config.toml", "update-check.json"] {
        let path = fixture.0.join("state").join(path);
        sources.push((path.clone(), fs::read(path).unwrap()));
    }
    for args in [
        vec!["sys", "list"],
        vec!["sys", "list", "--all"],
        vec!["sys", "info", "--", "--help"],
        vec!["sys", "info", "--", "--version"],
    ] {
        let result = fixture
            .command()
            .env_remove("SUDO_USER")
            .env("NO_COLOR", "1")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(0), "{args:?}: {result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains(encoded), "{text:?}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(
            !text.lines().any(|line| line.starts_with("FORGED=")),
            "{text:?}"
        );
        for (path, before) in &sources {
            assert_eq!(&fs::read(path).unwrap(), before, "{path:?}");
        }
        for path in [
            "trust.toml",
            "sys-manifest.toml",
            "app-manifest.toml",
            "shell-manifest.toml",
        ] {
            assert!(!fixture.0.join("state").join(path).exists());
        }
    }
}

#[cfg(windows)]
const SYS_POWERSHELL_CACHE: &str = "home/AppData/Local/Microsoft/Windows/PowerShell";

fn sys_output_state(fixture: &Fixture) -> UpgradeTreeState {
    let state = upgrade_tree_state(&fixture.0);
    #[cfg(windows)]
    {
        let mut state = state;
        // The read-only NRPT query starts system PowerShell, which writes a
        // startup cache and transient files in this isolated user's TEMP.
        let dir = std::path::Path::new(SYS_POWERSHELL_CACHE);
        let cache = dir.join("StartupProfileData-NonInteractive");
        if state.remove(&cache).is_some() {
            assert!(
                fs::symlink_metadata(fixture.0.join(cache))
                    .unwrap()
                    .is_file()
            );
        }
        for path in [dir, std::path::Path::new("tmp")] {
            assert!(fs::symlink_metadata(fixture.0.join(path)).unwrap().is_dir());
            state.get_mut(path).unwrap().1 = std::time::UNIX_EPOCH;
        }
        state
    }
    #[cfg(not(windows))]
    state
}

fn sys_output_baseline(fixture: &Fixture) -> impl Fn() + '_ {
    #[cfg(windows)]
    fs::create_dir_all(fixture.0.join(SYS_POWERSHELL_CACHE)).unwrap();
    let before = sys_output_state(fixture);
    move || assert_eq!(sys_output_state(fixture), before)
}

#[cfg(windows)]
#[test]
fn sys_output_cache_exception_still_detects_other_files_and_receipt_changes() {
    let fixture = sys_output_fixture();
    let cache = fixture.0.join(SYS_POWERSHELL_CACHE);
    fs::create_dir_all(&cache).unwrap();
    let receipt = fixture.0.join("state/sys-manifest.toml");
    fs::write(&receipt, "before").unwrap();
    let before = sys_output_state(&fixture);
    fs::write(cache.join("StartupProfileData-NonInteractive"), "cache").unwrap();
    assert_eq!(sys_output_state(&fixture), before);
    fs::write(cache.join("unexpected"), "persistent").unwrap();
    assert_ne!(sys_output_state(&fixture), before);
    fs::remove_file(cache.join("unexpected")).unwrap();
    assert_eq!(sys_output_state(&fixture), before);
    fs::write(receipt, "after").unwrap();
    assert_ne!(sys_output_state(&fixture), before);
}

#[test]
fn sys_output_hints_preserve_leading_hyphen_ids_through_shell_and_clap() {
    let fixture = sys_output_fixture();
    let unchanged = sys_output_baseline(&fixture);
    for (id, action) in [
        ("--help", "bootstrap"),
        ("--version", "enable"),
        ("plain", "enable"),
    ] {
        let info = fixture.run_expect_code(&["sys", "info", "--", id], 0);
        unchanged();
        let text = String::from_utf8(info.stdout).unwrap();
        let hint = text
            .split_once("Next: run `")
            .unwrap()
            .1
            .split('`')
            .next()
            .unwrap();
        let operand = if id.starts_with('-') {
            format!("-- {id}")
        } else {
            id.to_string()
        };
        assert_eq!(hint, format!("shine sys {action} {operand}"));
        let preview = hint.replace(
            &format!("sys {action} "),
            &format!("sys {action} --dry-run "),
        );
        #[cfg(unix)]
        let shell = {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                &format!(
                    "shine() {{ {} \"$@\"; }}; {preview}",
                    shine_core::shell_quote::posix_single_quote(env!("CARGO_BIN_EXE_shine"))
                ),
            ]);
            command
        };
        #[cfg(windows)]
        let shell = {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "Set-Alias shine {}; {preview}; exit $LASTEXITCODE",
                    shine_core::shell_quote::powershell_single_quote(env!("CARGO_BIN_EXE_shine"))
                ),
            ]);
            command
        };
        let copied = fixture
            .configure(shell)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        unchanged();
        let direct = fixture.run_expect_code(&["sys", action, "--dry-run", "--", id], 0);
        unchanged();
        assert_eq!(copied.status.code(), direct.status.code(), "{copied:?}");
        assert_eq!(
            String::from_utf8_lossy(&copied.stdout)
                .lines()
                .collect::<Vec<_>>(),
            String::from_utf8_lossy(&direct.stdout)
                .lines()
                .collect::<Vec<_>>()
        );
        assert_eq!(copied.stderr, direct.stderr);
    }
    let listed = fixture.run(&["sys", "list"]);
    let text = String::from_utf8(listed.stdout).unwrap();
    assert!(
        text.contains("Run: shine sys enable -- --version"),
        "{text}"
    );
    assert!(text.contains("Run: shine sys enable plain"), "{text}");
    unchanged();
}

#[test]
fn sys_output_labels_escape_controls_without_changing_receipts_or_approval() {
    let fixture = sys_output_fixture();
    // The non-preview enable command initializes bin before requesting approval.
    fs::create_dir(fixture.0.join("state/bin")).unwrap();
    let unchanged = sys_output_baseline(&fixture);
    let raw = "Managed\n\r\t\u{1b}[2J中文é";
    let displayed = r"Managed\n\r\t\u{1b}[2J中文é";
    for args in [
        vec!["sys", "list"],
        vec!["sys", "info", "--", "--version"],
        vec!["sys", "enable", "--dry-run", "--", "--version"],
    ] {
        let output = fixture.run_expect_code(&args, 0);
        unchanged();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(displayed), "{text}");
        assert!(
            !text.contains(raw) && !text.contains(['\r', '\t', '\u{1b}']),
            "{text:?}"
        );
    }
    let denied = fixture.run_expect_code(&["sys", "enable", "--", "--version"], 1);
    assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
    unchanged();
}

#[test]
fn sys_output_detection_preserves_literal_argv_in_the_native_shell() {
    let fixture = sys_output_fixture();
    let output = fixture.run_expect_code(&["sys", "info", "--", "--help"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    let detection = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Detection"))
        .unwrap()
        .trim();
    #[cfg(unix)]
    let shell = {
        use std::os::unix::fs::PermissionsExt;
        let bin = fixture.0.join("bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join("if");
        fs::write(&program, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new("/bin/sh");
        command.env("PATH", bin).args(["-c", detection]);
        command
    };
    #[cfg(windows)]
    let shell = {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command", &format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); Set-Item -Path Function:if -Value {{ $args | ForEach-Object {{ [Console]::WriteLine($_) }} }}; {detection}")]);
        command
    };
    let copied = fixture.configure(shell).output().unwrap();
    assert_eq!(copied.status.code(), Some(0), "{copied:?}");
    assert!(copied.stderr.is_empty(), "{copied:?}");
    assert_eq!(
        String::from_utf8(copied.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["two words", "it's", "$HOME", "a;b", "`literal`", "中文"]
    );
    assert!(!fixture.0.join("state/sys-manifest.toml").exists());
}

#[test]
fn lint_validation_hints_recheck_the_original_input_without_changing_json() {
    let fixture = Fixture::new();
    let good = fixture.0.join("app/good");
    fs::create_dir_all(&good).unwrap();
    // PowerShell expands Windows 8.3 cwd aliases; give both launches the same spelling,
    // including when the missing operand cannot itself be canonicalized.
    let good = fs::canonicalize(good).unwrap();
    let metadata =
        "metadata_schema_version = 2\ndest = '~/.config/good'\n[[files]]\nsource = 'config.txt'\n";
    fs::write(good.join("shine.toml"), metadata).unwrap();
    fs::write(good.join("config.txt"), "fixture\n").unwrap();
    for name in ["bad space", "it's"] {
        let bad = fixture.0.join("app").join(name);
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("shine.toml"), "[[files]\n").unwrap();
    }
    let default = fixture.run_in(&good, &["preset", "validate"]);
    assert_eq!(default.status.code(), Some(0), "{default:?}");
    for (path, missing) in [
        ("../bad space", false),
        ("../it's", false),
        ("-missing", true),
        ("../missing space", true),
    ] {
        let run =
            |format| fixture.run_in(&good, &["preset", "lint", "--format", format, "--", path]);
        let text = run("text");
        let json = run("json");
        for output in [&text, &json] {
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
        }
        let text = String::from_utf8(text.stdout).unwrap();
        let hint = text
            .split_once("run `")
            .unwrap()
            .1
            .split('`')
            .next()
            .unwrap();
        #[cfg(unix)]
        let shell = {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                &format!(
                    "shine() {{ {} \"$@\"; }}; {hint}",
                    shine_core::shell_quote::posix_single_quote(env!("CARGO_BIN_EXE_shine"))
                ),
            ]);
            command
        };
        #[cfg(windows)]
        let shell = {
            let mut command = Command::new("powershell.exe");
            command.args(["-NoProfile", "-NonInteractive", "-Command"]);
            command.arg(format!(
                "Set-Alias shine {}; {hint}; exit $LASTEXITCODE",
                shine_core::shell_quote::powershell_single_quote(env!("CARGO_BIN_EXE_shine"))
            ));
            command
        };
        let hinted = fixture
            .configure(shell)
            .current_dir(&good)
            .output()
            .unwrap();
        let explicit = fixture.run_in(&good, &["preset", "validate", "--", path]);
        assert_eq!(hinted.status.code(), Some(1), "{hinted:?}");
        // PowerShell may re-emit native stdout with CRLF line endings.
        assert_eq!(
            std::str::from_utf8(&hinted.stdout)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            std::str::from_utf8(&explicit.stdout)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            "{hint}"
        );
        assert_eq!(hinted.stderr, explicit.stderr, "{hint}");
        let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(report["valid"], false);
        assert_eq!(
            report["diagnostics"][0]["message"],
            if missing {
                "preset input could not be loaded; run `shine preset validate` for path details"
            } else {
                "static validation failed; run `shine preset validate` for details"
            }
        );
    }
    assert_eq!(
        fs::read_to_string(good.join("shine.toml")).unwrap(),
        metadata
    );
    assert!(!fixture.0.join("state").exists());
}

#[cfg(unix)]
#[test]
fn lint_non_utf8_path_does_not_suggest_a_different_valid_input() {
    use std::os::unix::ffi::OsStringExt;
    let fixture = Fixture::new();
    let original = PathBuf::from(std::ffi::OsString::from_vec(
        b"checkout-\xff/app/demo".to_vec(),
    ));
    let replacement = fixture.0.join("checkout-\u{fffd}/app/demo");
    fs::create_dir_all(&replacement).unwrap();
    let metadata =
        "metadata_schema_version = 2\ndest = '~/.config/demo'\n[[files]]\nsource = 'config.txt'\n";
    fs::write(replacement.join("shine.toml"), metadata).unwrap();
    fs::write(replacement.join("config.txt"), "fixture\n").unwrap();
    // The lossy spelling is a distinct, valid input. Never suggest validating it.
    let valid = fixture
        .command()
        .args(["preset", "validate"])
        .arg(&replacement)
        .output()
        .unwrap();
    assert_eq!(valid.status.code(), Some(0), "{valid:?}");
    let run = |format| {
        fixture
            .command()
            .args(["preset", "lint", "--format", format, "--"])
            .arg(&original)
            .output()
            .unwrap()
    };
    let text = run("text");
    let json = run("json");
    for output in [&text, &json] {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(
        text.contains(
            "preset validate with the original PATH (non-UTF-8; copyable command omitted)"
        ),
        "{text}"
    );
    assert!(!text.contains("`shine preset validate"), "{text}");
    assert!(!text.contains('\u{fffd}'), "{text}");
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["valid"], false);
    assert_eq!(report["diagnostics"][0]["code"], "invalid_input");
    assert_eq!(
        report["diagnostics"][0]["message"],
        "preset input could not be loaded; run `shine preset validate` for path details"
    );
    assert_eq!(
        fs::read_to_string(replacement.join("shine.toml")).unwrap(),
        metadata
    );
    assert_eq!(
        fs::read(replacement.join("config.txt")).unwrap(),
        b"fixture\n"
    );
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn broker_policy_list_escapes_controls_without_changing_stored_values() {
    for (project, ssh_target, row) in [
        (
            "API's \"build\" \\ path",
            "example.invalid",
            "review: example.invalid (API's \"build\" \\ path)\n",
        ),
        (
            "api)\nforged: host (injected\r\t\u{1b}[31m",
            "example.invalid\talias",
            r"review: example.invalid\talias (api)\nforged: host (injected\r\t\u{1b}[31m)",
        ),
    ] {
        let fixture = Fixture::new();
        let workspace = fixture.0.join("shine.workspace.toml");
        fs::write(&workspace, "version = 2\n[env]\nfiles = ['env.toml']\n").unwrap();
        let source = "version = 1\n[secret]\nTOKEN = true\n[payload]\ndata = 'not-decrypted-by-policy-commands'\n";
        fs::write(fixture.0.join("env.toml"), source).unwrap();
        let added = fixture
            .command()
            .args([
                "env",
                "broker",
                "policy",
                "add",
                "--name",
                "review",
                "--project",
                project,
                "--ssh-target",
                ssh_target,
                "--workspace",
            ])
            .arg(&workspace)
            .args([
                "--mode",
                "dev",
                "--release",
                "TOKEN",
                "--",
                "echo",
                "never executed",
            ])
            .output()
            .unwrap();
        assert_eq!(added.status.code(), Some(0), "{added:?}");
        assert!(added.stderr.is_empty(), "{added:?}");
        let policy = fixture.0.join("state/ssh-secret-broker.toml");
        let before = fs::read(&policy).unwrap();
        let listed = fixture.run(&["env", "broker", "policy", "list"]);
        assert_eq!(listed.status.code(), Some(0), "{listed:?}");
        assert!(listed.stderr.is_empty(), "{listed:?}");
        let text = String::from_utf8(listed.stdout).unwrap();
        assert_eq!(text.trim_end_matches('\n'), row.trim_end_matches('\n'));
        assert_eq!(text.lines().count(), 1);
        assert!(!text.contains(['\r', '\t', '\u{1b}']));
        let info = fixture.run(&["env", "broker", "policy", "info", "review"]);
        assert_eq!(info.status.code(), Some(0), "{info:?}");
        assert!(info.stderr.is_empty(), "{info:?}");
        let decoded: toml::Value =
            toml::from_str(std::str::from_utf8(&info.stdout).unwrap()).unwrap();
        assert_eq!(decoded["project"].as_str(), Some(project));
        assert_eq!(decoded["ssh_target"].as_str(), Some(ssh_target));
        assert_eq!(fs::read(&policy).unwrap(), before);
        assert_eq!(
            fs::read_to_string(fixture.0.join("env.toml")).unwrap(),
            source
        );
    }
}

#[test]
fn preset_test_fails_unmatched_fixture_trust_and_runs_the_blocked_plan_case() {
    let fixture = Fixture::new();
    let category = fixture.0.join("shell/demo");
    fs::create_dir_all(&category).unwrap();
    fs::write(
        category.join("shine.toml"),
        "metadata_schema_version=2\n[[files]]\nsource='tool.sh'\ntarget='tool'\n",
    )
    .unwrap();
    fs::write(category.join("tool.sh"), "# fixture command\n").unwrap();
    for (target, capability) in [
        ("shell/demo/typo", "shell-command"),
        ("shell/demo/tool", "app-hook"),
    ] {
        fs::write(
            category.join("shine.test.toml"),
            format!(
                r#"schema_version=1
[[cases]]
name='unmatched grant'
platform='linux'
[[cases.host.trust]]
target='{target}'
capability='{capability}'
[cases.expect]
ready=false

[[cases]]
name='missing grant'
platform='linux'
[cases.expect]
ready=false
"#
            ),
        )
        .unwrap();
        let output =
            fixture.run_expect_code(&["preset", "test", "shell/demo", "--format", "json"], 1);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["complete"], true);
        assert_eq!(
            report["summary"],
            serde_json::json!({"cases": 2, "passed": 1, "failed": 1})
        );
        let cases = report["cases"].as_array().unwrap();
        let named = |name: &str| cases.iter().find(|case| case["name"] == name).unwrap();
        let unmatched = named("unmatched grant");
        assert_eq!(unmatched["passed"], false);
        assert_eq!(
            unmatched["failure_codes"],
            serde_json::json!(["fixture_trust_requirement_unavailable"])
        );
        assert_eq!(unmatched["failed_trust_target"], target);
        assert_eq!(unmatched["actual_plan_kinds"], serde_json::json!([]));
        let blocked = named("missing grant");
        assert_eq!(blocked["passed"], true);
        assert_eq!(blocked["actual_valid"], true);
        assert_eq!(blocked["actual_ready"], false);
        assert_eq!(
            blocked["actual_plan_kinds"],
            serde_json::json!(["lifecycle-install"])
        );
        assert!(
            blocked["actual_step_diagnostic_codes"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("shell_external_code_not_allowed"))
        );
    }
}

#[test]
fn preset_test_resolves_sys_script_trust_from_the_category_under_test() {
    for (os_id, target, exit_code) in [
        ("arch", "sys/tool", 0),
        ("ubuntu", "sys/tool", 0),
        ("arch", "sys/typo", 1),
    ] {
        let fixture = Fixture::new();
        let path = format!("sys/{os_id}");
        let category = fixture.0.join(&path);
        fs::create_dir_all(category.join("install")).unwrap();
        fs::write(category.join("install/tool.sh"), "#!/bin/sh\n# fixture\n").unwrap();
        fs::write(
            category.join("shine.toml"),
            r#"version = 2
[[items]]
id = "tool"
label = "Tool"
detect = { kind = "command", command = "tool", version_args = ["--version"] }
install = { kind = "script", path = "install/tool.sh" }
permissions = { schema_version = 1, filesystem = [{ access = ["execute"], base = "preset", path = "install/tool.sh" }] }
"#,
        )
        .unwrap();
        fs::write(
            category.join("shine.test.toml"),
            format!(
                r#"schema_version = 1
[[cases]]
name = "bootstrap tool"
platform = "linux"
[[cases.host.trust]]
target = "{target}"
capability = "sys-bootstrap-script"
[cases.expect]
ready = true
plan_kinds = ["bootstrap"]
actions = ["execute"]
"#
            ),
        )
        .unwrap();
        let output =
            fixture.run_expect_code(&["preset", "test", &path, "--format", "json"], exit_code);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["complete"], true);
        let case = &report["cases"][0];
        assert_eq!(case["name"], "bootstrap tool");
        assert_eq!(case["passed"], exit_code == 0, "{case}");
        if exit_code == 0 {
            assert_eq!(case["actual_valid"], true);
            assert_eq!(case["actual_ready"], true);
            assert_eq!(case["actual_plan_kinds"], serde_json::json!(["bootstrap"]));
            assert_eq!(case["actual_actions"], serde_json::json!(["execute"]));
        } else {
            assert_eq!(
                case["failure_codes"],
                serde_json::json!(["fixture_trust_requirement_unavailable"])
            );
            assert_eq!(case["failed_trust_target"], target);
            assert_eq!(case["actual_plan_kinds"], serde_json::json!([]));
        }
    }
}

#[test]
fn sys_authoring_checks_the_category_platform_before_planning() {
    let fixture = Fixture::new();
    let category = fixture.0.join("sys/arch");
    fs::create_dir_all(&category).unwrap();
    fs::write(
        category.join("shine.toml"),
        r#"version = 2
[[items]]
id = "neovim"
label = "Neovim"
detect = { kind = "command", command = "nvim" }
install = { kind = "package", provider = "pacman", package = "neovim" }
"#,
    )
    .unwrap();
    for platform in ["linux", "windows", "macos"] {
        let linux = platform == "linux";
        let output = fixture.run_expect_code(
            &[
                "preset",
                "plan",
                "sys/arch",
                "--platform",
                platform,
                "--format",
                "json",
            ],
            i32::from(!linux),
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["target"], "sys/arch");
        assert_eq!(report["platform"], platform);
        assert_eq!(report["ready"], linux);
        if linux {
            let plan = &report["plans"][0];
            assert_eq!(plan["kind"], "bootstrap");
            assert!(
                plan["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|step| step["target"] == "sys/neovim"
                        && step["action"] == "execute"
                        && step["diagnostic_codes"]
                            == serde_json::json!(["sys_pacman_existing_database"]))
            );
        } else {
            assert!(report.get("plans").is_none());
            let mismatch = report["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["code"] == "sys_category_platform_mismatch")
                .unwrap();
            let message = mismatch["message"].as_str().unwrap();
            assert!(
                message.contains("sys/arch") && message.contains(platform),
                "{message}"
            );
        }
    }
    fs::write(
        category.join("shine.test.toml"),
        "schema_version=1\n[[cases]]\nname='Windows bootstrap'\nplatform='windows'\n[cases.expect]\nready=true\n",
    )
    .unwrap();
    let output = fixture.run_expect_code(&["preset", "test", "sys/arch", "--format", "json"], 1);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let case = &report["cases"][0];
    assert_eq!(case["name"], "Windows bootstrap");
    assert_eq!(case["passed"], false);
    assert_eq!(case["actual_ready"], false);
    assert_eq!(
        case["actual_diagnostic_codes"],
        serde_json::json!(["sys_category_platform_mismatch"])
    );
    assert_eq!(case["actual_plan_kinds"], serde_json::json!([]));
    assert_eq!(case["actual_actions"], serde_json::json!([]));
}

#[test]
fn preset_test_text_keeps_control_names_on_one_row_and_preserves_json_and_exit_status() {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    let metadata =
        "metadata_schema_version = 2\ndest = '~/.config/demo'\n[[files]]\nsource = 'config.txt'\n";
    fs::write(category.join("shine.toml"), metadata).unwrap();
    fs::write(category.join("config.txt"), "fixture\n").unwrap();
    for (name, passed) in [
        ("ordinary name", true),
        ("case\n  PASS forged\r\t\u{1b}[31m", false),
    ] {
        let source = format!(
            "schema_version = 1\n[[cases]]\nname = {}\nplatform = 'linux'\n[cases.expect]\nvalid = {passed}\n",
            toml::Value::String(name.into())
        );
        fs::write(category.join("shine.test.toml"), &source).unwrap();
        let run = |json| {
            let mut command = fixture.command();
            command
                .env("NO_COLOR", "1")
                .args(["preset", "test"])
                .arg(&category);
            if json {
                command.args(["--format", "json"]);
            }
            command.output().unwrap()
        };
        let text = run(false);
        let json = run(true);
        for output in [&text, &json] {
            assert_eq!(output.status.code(), Some(i32::from(!passed)), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
        }
        let text = String::from_utf8(text.stdout).unwrap();
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("  PASS ") || line.starts_with("  FAIL "))
                .count(),
            1,
            "{text}"
        );
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        if passed {
            assert!(text.contains("PASS ordinary name (linux)"), "{text}");
            assert!(text.contains("Summary: 1 case, 1 passed, 0 failed"));
        } else {
            assert!(
                text.contains(r"FAIL case\n  PASS forged\r\t\u{1b}[31m"),
                "{text}"
            );
            assert!(text.contains("Summary: 1 case, 0 passed, 1 failed"));
        }
        let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(report["cases"].as_array().unwrap().len(), 1);
        assert_eq!(report["cases"][0]["name"], name);
        assert_eq!(report["cases"][0]["passed"], passed);
        assert_eq!(
            fs::read_to_string(category.join("shine.test.toml")).unwrap(),
            source
        );
        assert_eq!(
            fs::read_to_string(category.join("shine.toml")).unwrap(),
            metadata
        );
    }
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn dotenv_export_distinguishes_missing_and_invalid_layers() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("shine.workspace.toml"),
        "version=2\n[env]\nfiles=['base.toml','override.toml']\n",
    )
    .unwrap();
    fs::write(
        fixture.0.join("base.toml"),
        "version=1\n[plain]\nSERVICE='base'\n",
    )
    .unwrap();
    let destination = fixture.0.join("out.env");
    let export = [
        "env",
        "workspace",
        "export",
        "--format",
        "dotenv",
        "--mode",
        "dev",
        "--output",
        "out.env",
        "--force",
    ];
    fixture.run_expect_code(&export, 0);
    assert_eq!(
        fs::read_to_string(&destination).unwrap(),
        "SERVICE=\"base\"\n"
    );

    fs::create_dir(fixture.0.join("override.toml")).unwrap();
    fs::write(&destination, "previous export").unwrap();
    for flags in [&["--dry-run"][..], &[]] {
        let output = fixture.run_expect_code(&[export.as_slice(), flags].concat(), 1);
        assert_stderr_contains(&output, "override.toml");
        assert_eq!(fs::read_to_string(&destination).unwrap(), "previous export");
    }
}

#[test]
fn dotenv_import_preflights_every_forced_target() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join(".env"), "SERVICE=imported\n").unwrap();
    let source = fixture.0.join(".env.shine.toml");
    fs::write(&source, "hand edited").unwrap();
    fs::create_dir(fixture.0.join("shine.workspace.toml")).unwrap();
    for flags in [&["--dry-run"][..], &[]] {
        let args = [
            &["env", "workspace", "init", "--from-dotenv", "--force"][..],
            flags,
        ]
        .concat();
        let output = fixture.run_expect_code(&args, 1);
        assert_stderr_contains(&output, "shine.workspace.toml");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(fs::read_to_string(&source).unwrap(), "hand edited");
    }
}

#[test]
fn dotenv_import_checks_case_aliases_before_preview_or_writes() {
    let init = &["env", "workspace", "init", "--from-dotenv"][..];
    for (source, alias, modes) in [
        (
            ".env.dev",
            ".env.DEV",
            &["--mode", "dev", "--mode", "DEV"][..],
        ),
        (".env.dev", ".env.DEV", &[]),
        (".env.local", ".env.LOCAL", &["--mode", "LOCAL"]),
    ] {
        let fixture = Fixture::new();
        let root = &fixture.0;
        fs::write(root.join(".env"), "BASE=unchanged\n").unwrap();
        fs::write(root.join(source), "VALUE=lower\n").unwrap();
        if modes.is_empty() {
            fs::write(root.join(".env.DEV.local"), "LOCAL=upper\n").unwrap();
        }
        let first = format!("{source}.shine.toml");
        let second = format!("{alias}.shine.toml");
        if !root.join(alias).is_file() {
            // The missing spelling must stay optional on case-sensitive filesystems.
            fixture.run_expect_code(&[init, modes].concat(), 0);
            assert!(root.join(first).is_file());
            assert!(!root.join(second).exists());
            if modes.is_empty() {
                assert!(root.join(".env.DEV.local.shine.toml").is_file());
            }
            continue;
        }

        for force in [false, true] {
            if force {
                for path in [".env.shine.toml", &first, "shine.workspace.toml"] {
                    fs::write(root.join(path), "hand edited").unwrap();
                }
            }
            let before = upgrade_tree_state(root);
            for flags in [&["--dry-run"][..], &[]] {
                let mut args = [init, modes, flags].concat();
                if force {
                    args.push("--force");
                }
                let output = fixture.run_expect_code(&args, 1);
                let error = String::from_utf8_lossy(&output.stderr);
                assert!(error.contains(&first) && error.contains(&second), "{error}");
                assert!(output.stdout.is_empty(), "{output:?}");
                assert_eq!(upgrade_tree_state(root), before);
            }
        }
    }
}

#[test]
fn dotenv_import_preserves_distinct_case_sensitive_mode_files() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    fs::write(root.join(".env.dev"), "VALUE=lower\n").unwrap();
    if root.join(".env.DEV").exists() {
        return;
    }
    fs::write(root.join(".env.DEV"), "VALUE=upper\n").unwrap();
    let init = [
        "env",
        "workspace",
        "init",
        "--from-dotenv",
        "--mode",
        "dev",
        "--mode",
        "DEV",
    ];
    fixture.run_expect_code(&[init.as_slice(), &["--dry-run"]].concat(), 0);
    fixture.run_expect_code(&init, 0);
    for (mode, expected) in [("dev", "lower"), ("DEV", "upper")] {
        let path = root.join(format!(".env.{mode}.shine.toml"));
        let source: toml::Table = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(source["plain"]["VALUE"].as_str(), Some(expected));
    }
}

#[test]
fn dotenv_import_local_mode_processes_each_source_once() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join(".env.local"), "SERVICE=local\n").unwrap();
    fs::write(fixture.0.join(".env.local.local"), "SERVICE=overridden\n").unwrap();
    let init = [
        "env",
        "workspace",
        "init",
        "--from-dotenv",
        "--mode",
        "local",
    ];
    for flags in [&["--dry-run"][..], &[]] {
        let output = fixture.run_expect_code(&[init.as_slice(), flags].concat(), 0);
        let text = String::from_utf8(output.stdout).unwrap();
        for name in [
            ".env.local.shine.toml",
            ".env.local.local.shine.toml",
            "shine.workspace.toml",
        ] {
            assert_eq!(
                text.lines().filter(|line| line.ends_with(name)).count(),
                1,
                "{text}"
            );
            assert_eq!(fixture.0.join(name).is_file(), flags.is_empty());
        }
    }
    fixture.run_expect_code(
        &[
            "env",
            "workspace",
            "export",
            "--mode",
            "local",
            "--format",
            "dotenv",
            "--output",
            "out.env",
        ],
        0,
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("out.env")).unwrap(),
        "SERVICE=\"overridden\"\n"
    );
}

#[test]
fn dotenv_import_ignores_unrelated_project_config() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "").unwrap();
    fs::write(fixture.0.join("shine.env.toml"), "broken = [").unwrap();
    fs::write(fixture.0.join(".env"), "SERVICE=imported\n").unwrap();
    let init = ["env", "workspace", "init", "--from-dotenv"];
    for flags in [&["--dry-run"][..], &[]] {
        fixture.run_expect_code(&[init.as_slice(), flags].concat(), 0);
        assert_eq!(
            fixture.0.join("shine.workspace.toml").is_file(),
            flags.is_empty()
        );
        assert!(!fixture.0.join("state").exists());
    }
    fixture.run_expect_code(
        &[
            "env",
            "workspace",
            "export",
            "--format",
            "dotenv",
            "--mode",
            "development",
            "--output",
            "out.env",
        ],
        0,
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("out.env")).unwrap(),
        "SERVICE=\"imported\"\n"
    );
    // Workspace export only consumes the imported sources. A direct Env read
    // still needs the damaged project sidecar and must not return a value.
    let lookup = fixture.run_expect_code(&["env", "get", "SERVICE"], 1);
    assert!(lookup.stdout.is_empty());
    assert_stderr_contains(&lookup, "shine.env.toml");
    assert!(!fixture.0.join("state").exists());
}

#[cfg(unix)]
#[test]
fn local_status_ignores_unrelated_project_config() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "").unwrap();
    fs::write(fixture.0.join("shine.env.toml"), "broken = [").unwrap();
    let output = fixture
        .command()
        .env("SHINE_SSH_SESSION", "test-session")
        .env("SHINE_SSH_TOKEN", "test-token")
        .env("SHINE_SSH_REMOTE_SOCK", "missing.sock")
        .args(["local", "status"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("test-session") && text.contains("connection: unreachable"),
        "{text}"
    );
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn dotenv_import_force_reports_writes_and_preserves_preview_and_conflict_boundaries() {
    let fixture = Fixture::new();
    let input = fixture.0.join(".env");
    fs::write(&input, "PUBLIC=original\n").unwrap();
    let run = |flags: &[&str]| {
        fixture
            .command()
            .args(["env", "workspace", "init", "--from-dotenv"])
            .args(flags)
            .output()
            .unwrap()
    };
    let preview = run(&["--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_eq!(
        String::from_utf8(preview.stdout).unwrap(),
        "Would create .env.shine.toml\nWould create shine.workspace.toml\n"
    );
    let source = fixture.0.join(".env.shine.toml");
    let workspace = fixture.0.join("shine.workspace.toml");
    assert!(!source.exists() && !workspace.exists());
    let created = run(&[]);
    assert!(created.status.success(), "{created:?}");
    assert_eq!(
        String::from_utf8(created.stdout).unwrap(),
        "Created .env.shine.toml\nCreated shine.workspace.toml\n"
    );
    let original = [fs::read(&source).unwrap(), fs::read(&workspace).unwrap()];
    fs::write(&input, "PUBLIC=updated\n").unwrap();
    for flags in [&["--force", "--dry-run"][..], &[][..]] {
        let output = run(flags);
        if flags.is_empty() {
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
        } else {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                "Would write (replace if present) .env.shine.toml\nWould write (replace if present) shine.workspace.toml\n"
            );
        }
        assert_eq!(
            [fs::read(&source).unwrap(), fs::read(&workspace).unwrap()],
            original
        );
    }
    let written = run(&["--force"]);
    assert!(written.status.success(), "{written:?}");
    assert_eq!(
        String::from_utf8(written.stdout).unwrap(),
        "Wrote (replacing if present) .env.shine.toml\nWrote (replacing if present) shine.workspace.toml\n"
    );
    let imported: toml::Value = toml::from_str(&fs::read_to_string(&source).unwrap()).unwrap();
    assert_eq!(imported["plain"]["PUBLIC"].as_str(), Some("updated"));
    assert_eq!(fs::read(&workspace).unwrap(), original[1]);
    assert_eq!(fs::read_to_string(&input).unwrap(), "PUBLIC=updated\n");
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn f18_recovery_does_not_echo_damaged_journal_contents() {
    for (command, journal, bytes) in [
        (
            "app",
            "app-operation-journal.toml",
            "PRIVATE_CANARY = [bad]",
        ),
        (
            "shell",
            "shell-operation-journal.toml",
            "PRIVATE_CANARY = [bad]",
        ),
        (
            "sys",
            "sys-operation-journal.toml",
            "PRIVATE_CANARY = [bad]",
        ),
    ] {
        let f = Fixture::new();
        let root = f.0.join("state");
        fs::create_dir(&root).unwrap();
        let path = root.join(journal);
        fs::write(&path, bytes).unwrap();
        let output = f.run_expect_code(&[command, "recover", "--yes"], 1);
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("operation journal") && !error.contains("PRIVATE_CANARY"),
            "{error}"
        );
    }
}

#[test]
fn recovery_requires_the_selected_journal_even_in_a_broken_project() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("shine.config.toml")).unwrap();
    for (command, domain) in [("app", "App"), ("shell", "Shell"), ("sys", "Sys")] {
        let output = fixture.run_expect_code(&[command, "recover", "--yes"], 1);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains(&format!("no interrupted {domain} operation")),
            "{output:?}"
        );
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn stage45_recovery_restores_app_and_sys_backups_with_fresh_consent_in_a_broken_project() {
    use shine_core::action::{
        ActionIrV1, DeclarativeActionV1, ManagedFileCreationWithBackupSpecV1,
    };
    use shine_core::install::{backup_path, hash_content};

    for domain in ["app", "sys"] {
        let (fixture, state) = Fixture::with_empty_state();
        fs::write(fixture.0.join("shine.config.toml"), "[broken").unwrap();
        fs::write(fixture.0.join("shine.env.toml"), "[broken").unwrap();
        let destination = fixture.0.join("home/managed");
        let backup = backup_path(&destination);
        let original = b"original user file";
        let published = b"new content\n";
        fs::write(&destination, published).unwrap();
        fs::write(&backup, original).unwrap();
        let ir = ActionIrV1::new(
            "restore-backup",
            vec![DeclarativeActionV1::create_managed_file_with_backup(
                "copy",
                format!("{domain}/demo"),
                "file",
                ManagedFileCreationWithBackupSpecV1 {
                    destination: destination.clone(),
                    backup: backup.clone(),
                    original_hash: hash_content(original),
                    desired_hash: hash_content(published),
                    requires_admin: false,
                },
            )],
        );
        ir.validate().unwrap();
        let mut journal = serde_json::json!({
            "schema_version": 1, "action_ir": ir,
            "approval": { "schema_version": shine_core::plan::PLAN_APPROVAL_SCHEMA_VERSION,
                "plan_fingerprint": "0".repeat(64), "approved_permissions": [] },
        });
        if domain == "app" {
            journal["schema_version"] = 2.into();
            journal["actions"] = serde_json::json!([{"action_id":"copy","state":"applied"}]);
        } else {
            journal["state"] = "applied".into();
            journal["receipt"] = serde_json::json!({"desired": {
                "os_id":"test", "item_id":"demo", "label":"demo", "status":"installed",
                "updated_at":"test", "managed":true,
                "receipt":{"driver":"managed-file","version":1,"destination":destination,
                    "backup":backup,"content_hash":hash_content(published),"privileged":false}
            }});
        }
        let path = state.join(format!("{domain}-operation-journal.toml"));
        let bytes = toml::to_string(&journal).unwrap();
        fs::write(&path, &bytes).unwrap();
        let denied = fixture.run_no_color(&[domain, "recover"]);
        assert!(
            !denied.status.success()
                && String::from_utf8_lossy(&denied.stderr).contains("approval requires"),
            "{domain}: {denied:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        assert_eq!(fs::read(&destination).unwrap(), published);
        assert_eq!(fs::read(&backup).unwrap(), original);
        #[cfg(unix)]
        {
            let other = fixture.0.join("other");
            let old = fixture.0.join("old");
            let held = runtime_swap::duplicate(&state, &other, domain);
            let refused = during_admin_wait(
                &fixture,
                domain,
                &mut admin_wait_command(&fixture, domain),
                || {
                    fs::rename(&state, &old).unwrap();
                    fs::rename(&other, &state).unwrap();
                },
            );
            assert_failed_with(&refused, "retry");
            assert_eq!(runtime_swap::files(&old), runtime_swap::files(&state));
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
            assert_eq!(fs::read(&destination).unwrap(), published);
            assert_eq!(fs::read(&backup).unwrap(), original);
            drop(held);
            fs::rename(&state, &other).unwrap();
            fs::rename(&old, &state).unwrap();
        }
        let restored = fixture.run_no_color(&[domain, "recover", "--yes"]);
        assert!(restored.status.success(), "{domain}: {restored:?}");
        assert_stdout_contains(&restored, "rolled back 1");
        assert_eq!(fs::read(&destination).unwrap(), original);
        assert!(!path.exists() && !backup.exists());
        // Replaying the original evidence now finds the already restored state.
        fs::write(&path, &bytes).unwrap();
        let retry = fixture.run_expect_code(&[domain, "recover", "--yes"], 0);
        assert_stdout_contains(&retry, "only the operation journal");
        assert_eq!(fs::read(&destination).unwrap(), original);
        assert!(!path.exists() && !backup.exists());
    }
}

#[tokio::test]
async fn shell_recovery_reports_rollback_and_committed_cleanup_without_reversing_committed_content()
{
    use shine_core::action::{
        ActionIrV1, DeclarativeActionV1, ShellFileIdentityV1, ShellLauncherReceiptV1,
        ShellReceiptTransitionV1, ShellRenderedFileReplacementSpecV1, managed_file_rollback_path,
    };
    use shine_core::install::hash_content;
    use shine_core::runtime::{FileSystemObservationHost, RealHost};

    for committed in [false, true] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let presets = state.join("presets");
        let destination = state.join("rendered/shell/demo/run.ts");
        let rollback = managed_file_rollback_path(&destination);
        fs::create_dir_all(&presets).unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        fs::write(&destination, b"new content\n").unwrap();
        fs::write(&rollback, b"old content\n").unwrap();
        let previous_mode = RealHost.metadata(&rollback).await.unwrap().unix_mode;
        let desired_mode = RealHost.metadata(&destination).await.unwrap().unix_mode;
        let previous = ShellLauncherReceiptV1 {
            cache_helpers: Default::default(),
            snapshot_digest: None,
            launcher_format: None,
            launcher_config_dir: None,
            category: "demo".into(),
            command: "run".into(),
            mode: "snapshot".into(),
            source_path: presets.join("shell/demo/run.ts"),
            rendered_path: destination.clone(),
            runtime: "bun".into(),
            bun_dependencies: None,
            dependency_hash: None,
            transforms: vec!["template".into()],
            env: Vec::new(),
            needs_source: false,
            content_hash: hash_content(b"old source\n"),
        };
        let desired = ShellLauncherReceiptV1 {
            content_hash: hash_content(b"new source\n"),
            ..previous.clone()
        };
        let manifest = toml::to_string(&serde_json::json!({
            "schema_version": 1, "entries": [if committed { &desired } else { &previous }],
        }))
        .unwrap();
        fs::write(state.join("shell-manifest.toml"), &manifest).unwrap();
        let action_ir = ActionIrV1::new(
            "recovery-output-fixture",
            vec![DeclarativeActionV1::replace_shell_rendered_file(
                "rendered",
                "shell/demo/run",
                "rendered",
                ShellRenderedFileReplacementSpecV1 {
                    destination: destination.clone(),
                    previous: Some(ShellFileIdentityV1 {
                        content_hash: hash_content(b"old content\n"),
                        unix_mode: previous_mode,
                    }),
                    desired: ShellFileIdentityV1 {
                        content_hash: hash_content(b"new content\n"),
                        unix_mode: desired_mode,
                    },
                    receipts: vec![ShellReceiptTransitionV1 {
                        target: "shell/demo/run".into(),
                        previous: Some(Box::new(previous)),
                        desired: Box::new(desired),
                    }],
                },
            )],
        );
        action_ir.validate().unwrap();
        // The persisted approval is historical data; the CLI must review a fresh recovery Plan.
        let journal = toml::to_string(&serde_json::json!({
            "schema_version": 1, "action_ir": action_ir, "applied": ["rendered"],
            "receipt_committed": if committed { vec!["rendered"] } else { vec![] },
            "approval": { "schema_version": shine_core::plan::PLAN_APPROVAL_SCHEMA_VERSION,
                "plan_fingerprint": "0".repeat(64), "approved_permissions": [] },
        }))
        .unwrap();
        let journal_path = state.join("shell-operation-journal.toml");
        fs::write(&journal_path, &journal).unwrap();
        fs::write(fixture.0.join("shine.config.toml"), "[broken").unwrap();
        fs::write(state.join("shine.env.toml"), "INVALID = [").unwrap();
        fs::remove_dir(&presets).unwrap();
        let run = |args: &[&str]| {
            fixture
                .command()
                .env("SHINE_PRESETS", &presets)
                .env("NO_COLOR", "1")
                .args(args)
                .output()
                .unwrap()
        };
        let denied = run(&["shell", "recover"]);
        assert!(!denied.status.success(), "{denied:?}");
        assert_stderr_contains(&denied, "approval requires");
        assert_eq!(fs::read_to_string(&journal_path).unwrap(), journal);
        assert_eq!(fs::read(&destination).unwrap(), b"new content\n");
        assert_eq!(fs::read(&rollback).unwrap(), b"old content\n");
        assert!(!state.join("bin").exists() && !presets.exists());
        let output = run(&["shell", "recover", "--yes"]);
        assert!(output.status.success(), "{output:?}");
        assert!(
            fixture.0.join("tmp/shine-admin.lockfile").is_file(),
            "recovery must use the fixture's private operation lock"
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(text.contains("rolled back 1"), !committed, "{output:?}");
        assert_eq!(
            text.contains("cleanup for 1 committed"),
            committed,
            "{output:?}"
        );
        assert_eq!(
            fs::read(&destination).unwrap(),
            if committed {
                b"new content\n"
            } else {
                b"old content\n"
            }
        );
        assert!(!rollback.exists() && !journal_path.exists());
        assert_eq!(
            fs::read_to_string(state.join("shell-manifest.toml")).unwrap(),
            manifest
        );
        if committed {
            fs::write(&journal_path, &journal).unwrap();
            let output = run(&["shell", "recover", "--yes"]);
            assert!(output.status.success(), "{output:?}");
            assert_stdout_contains(&output, "only the operation journal");
            assert_eq!(fs::read(&destination).unwrap(), b"new content\n");
            assert!(!journal_path.exists());
        }
    }
}

#[test]
fn schema_and_invalid_validation_do_not_initialize_state() {
    let fixture = Fixture::new();
    let output = fixture.run(&["preset", "schema", "--format", "json"]);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
    assert!(!fixture.0.join("state").exists());
    fs::create_dir_all(fixture.0.join("app/broken")).unwrap();
    fs::write(fixture.0.join("app/broken/shine.toml"), "invalid = [").unwrap();
    let output = fixture.run(&["preset", "validate", "app/broken", "--format", "json"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn schema_output_errors_use_the_normal_failure_exit_without_initializing_state() {
    for format in ["text", "json"] {
        let fixture = Fixture::new();
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = fixture
            .command()
            .args(["preset", "schema", "--format", format])
            .stdout(writer)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.starts_with("Error:"), "{stderr}");
        assert!(
            !stderr.contains("panicked") && !stderr.contains("RUST_BACKTRACE"),
            "{stderr}"
        );
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn app_mutation_requires_consent_and_preserves_modified_files() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/app/demo");
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&preset).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let destination_toml =
        toml::Value::String(destination.to_string_lossy().into_owned()).to_string();
    fs::write(preset.join("shine.toml"), format!("metadata_schema_version = 2\ndest = {destination_toml}\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.txt'\n")).unwrap();
    fs::write(preset.join("config.txt"), "managed").unwrap();
    // An explicit external tree makes this fixture independent of embedded presets.
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("SHINE_PRESETS", state.join("presets"))
            .args(args)
            .output()
            .unwrap()
    };
    let rejected = run(&["app", "install", "demo"]);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert_stderr_contains(&rejected, "approval requires");
    assert!(!destination.exists());
    assert!(!state.join("app-manifest.toml").exists());
    let installed = run(&["app", "install", "demo", "--yes"]);
    assert!(installed.status.success(), "{installed:?}");
    assert_eq!(
        fs::read(destination.join("config.txt")).unwrap(),
        b"managed"
    );
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
    fs::write(destination.join("config.txt"), "user edit").unwrap();
    let removed = run(&["app", "uninstall", "demo", "--yes"]);
    assert_eq!(removed.status.code(), Some(1), "{removed:?}");
    assert!(String::from_utf8_lossy(&removed.stdout).contains("Uninstall incomplete"));
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    assert_eq!(
        fs::read(destination.join("config.txt")).unwrap(),
        b"user edit"
    );
}

fn write_app_fixture(fixture: &Fixture, category: &str, dest: &str, files: &[&str]) -> PathBuf {
    let preset = fixture.0.join("state/presets/app").join(category);
    fs::create_dir_all(&preset).unwrap();
    let mut metadata = format!("metadata_schema_version=2\ndest='~/{dest}'\n");
    for source in files {
        metadata.push_str(&format!("[[files]]\nsource='{source}'\n"));
        fs::write(preset.join(source), b"managed").unwrap();
    }
    let path = preset.join("shine.toml");
    fs::write(&path, metadata).unwrap();
    path
}

#[cfg(unix)]
fn interrupted_app_write(f: &Fixture, args: &[&str]) -> Output {
    let mut cmd = f.command();
    limit_file_size(&mut cmd, 64 * 1024);
    let out = cmd.args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let errno = format!("os error {}", libc::EFBIG);
    assert!(combined_output(&out).contains(&errno), "{out:?}");
    out
}

#[cfg(unix)]
#[test]
fn interrupted_same_hash_repair_leaves_copy_absent_for_retry() {
    let f = Fixture::with_cached_version();
    let meta = write_app_fixture(&f, "demo", "demo", &["data"]);
    let content = vec![b'x'; 128 * 1024];
    fs::write(meta.with_file_name("data"), &content).unwrap();
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let receipt = app_receipts(&f);
    let dest = &receipt.entries[0].destination;
    let interrupted = |operation: &str| {
        fs::remove_file(dest).unwrap();
        interrupted_app_write(&f, &[operation, "app/demo", "--yes"])
    };
    let upgrade = ["upgrade", "app/demo", "--yes"];
    for operation in ["upgrade", "install"] {
        interrupted(operation);
        assert_eq!(
            fs::symlink_metadata(dest).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(), 0);
        assert_eq!(app_receipts(&f), receipt);
        f.run_expect_code(&upgrade, 0);
        assert_eq!(fs::read(dest).unwrap(), content);
        assert_eq!(app_receipts(&f), receipt);
    }

    // A different hash needs its new receipt before a later creation can fail.
    write_app_fixture(&f, "demo", "demo", &["data", "later"]);
    fs::write(meta.with_file_name("later"), &content).unwrap();
    assert_stderr_contains(&interrupted("install"), "shine app recover");
    let committed = app_receipts(&f);
    assert_eq!(
        committed.entries[0].content_hash,
        shine_core::install::hash_content(b"managed")
    );
    f.run_expect_code(&["app", "recover", "--yes"], 0);
    assert_eq!(app_receipts(&f), committed);
    f.run_expect_code(&upgrade, 0);
    assert_eq!(fs::read(dest).unwrap(), b"managed");
    assert_eq!(fs::read(dest.with_file_name("later")).unwrap(), content);
    assert_stdout_contains(
        &f.run_expect_code(&["app", "info", "demo"], 0),
        "2 up to date",
    );
}

#[cfg(unix)]
#[test]
fn interrupted_reinstall_preserves_edits_and_recovers_generated_fallback() {
    for (generated, same_hash) in [(false, true), (false, false), (true, false)] {
        let f = Fixture::with_cached_version();
        let meta = write_app_fixture(&f, "demo", "demo", &["data"]);
        let next = vec![b'x'; 128 * 1024];
        if same_hash {
            fs::write(meta.with_file_name("data"), &next).unwrap();
        }
        if generated {
            add_auto_gate(&meta);
        }
        let mut args = vec!["install", "app/demo", "--yes"];
        f.run_expect_code(&args, 0);
        let receipt = app_receipts(&f);
        let dest = &receipt.entries[0].destination;
        if !generated {
            fs::write(dest, "edited").unwrap();
            args.push("--replace-managed");
        }
        let old = fs::read(dest).unwrap();
        fs::write(meta.with_file_name("data"), &next).unwrap();
        let out = interrupted_app_write(&f, &args);
        let rollback = shine_core::action::managed_file_rollback_path(dest);
        if !same_hash {
            assert_stderr_contains(&out, "shine app recover");
            assert!(!dest.try_exists().unwrap());
            assert_eq!(fs::read(&rollback).unwrap(), old);
            assert_eq!(app_receipts(&f), receipt);
            f.run_expect_code(&["app", "recover", "--yes"], 0);
        }
        assert!(!rollback.try_exists().unwrap());
        assert_eq!(fs::read(dest).unwrap(), old);
        assert_eq!(app_receipts(&f), receipt);
        f.run_expect_code(&args, 0);
        assert_eq!(fs::read(dest).unwrap(), next);
        assert_eq!(
            app_receipts(&f).entries[0].content_hash,
            shine_core::install::hash_content(&next)
        );
    }
}

#[cfg(unix)]
#[test]
fn interrupted_json_to_copy_repair_keeps_identical_bytes_absent_until_retry() {
    let f = Fixture::with_cached_version();
    configure_app_json_keys(&f, &["a"]);
    let source = f.0.join("state/presets/app/demo/data");
    fs::write(&source, format!(r#"{{"a":"{}"}}"#, "x".repeat(128 * 1024))).unwrap();
    let install = ["install", "app/demo", "--yes"];
    f.run_expect_code(&install, 0);
    let receipt = app_receipts(&f);
    let entry = &receipt.entries[0];
    let content = fs::read(&entry.destination).unwrap();
    assert_eq!(
        entry.content_hash,
        shine_core::install::hash_content(&content)
    );
    fs::remove_file(&entry.destination).unwrap();
    write_app_fixture(&f, "demo", "demo", &["data"]);
    fs::write(source, &content).unwrap();
    for op in ["install", "upgrade"] {
        let output = interrupted_app_write(&f, &[op, "app/demo", "--yes"]);
        assert_stderr_contains(&output, "shine app recover");
        assert!(!entry.destination.try_exists().unwrap());
        assert_eq!(app_receipts(&f), receipt);
        f.run_expect_code(&["app", "recover", "--yes"], 0);
        assert!(!entry.destination.try_exists().unwrap());
        assert_eq!(app_receipts(&f), receipt);
    }
    f.run_expect_code(&install, 0);
    assert_eq!(fs::read(&entry.destination).unwrap(), content);
    assert!(app_receipts(&f).entries[0].install_strategy.is_copy());
}

fn app_receipts(f: &Fixture) -> shine_core::install::AppManifest {
    toml::from_slice(&fs::read(f.0.join("state/app-manifest.toml")).unwrap()).unwrap()
}

const ADMIN_FILE: &str =
    "requires_admin=true\n[permissions]\nschema_version=1\nadministrator=true\n";

fn assert_app_receipt_kept(
    before: &shine_core::install::AppManifest,
    after: &shine_core::install::AppManifest,
    source: &str,
) {
    let expected = before.find_by_source(source).unwrap();
    assert_eq!(after.find_by_source(source), Some(expected));
}

fn stage41_sources(f: &Fixture) -> PathBuf {
    f.cache_stable_version("state");
    write_app_fixture(f, "demo", "demo", &["demo.conf"]);
    let sources = f.0.join("sources");
    fs::rename(f.0.join("state/presets"), &sources).unwrap();
    sources
}

#[test]
fn stage41_capture_preserves_conflicting_paths_before_opening_payloads() {
    let f = Fixture::new();
    let sources = stage41_sources(&f);
    let overlay = f.0.join("manual");
    fs::create_dir_all(overlay.join("app")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=3\npresets_overlay_dir='../manual'\n",
    )
    .unwrap();
    fs::write(overlay.join("app/demo"), "not a directory").unwrap();
    let install = || f.run_with_presets(&sources, &["install", "app/demo", "--yes"]);
    let output = install();
    assert_failed_with(&output, "also a directory");
    #[cfg(unix)]
    {
        fs::remove_file(overlay.join("app/demo")).unwrap();
        fs::write(sources.join(r"app\demo\demo.conf"), "alias").unwrap();
        let output = install();
        assert_failed_with(&output, "same logical path");
    }
    assert!(!f.0.join("home/demo/demo.conf").exists());
    assert!(!f.0.join("state/app-manifest.toml").exists());
}

#[test]
fn stage41_first_install_does_not_hash_its_own_lifecycle_lock() {
    let f = Fixture::new();
    let sources = stage41_sources(&f);
    let state = sources.join(".state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let output = f
        .command()
        .env("SHINE_PRESETS", &sources)
        .env("SHINE_CONFIG_DIR", &state)
        .args(["install", "app/demo", "--yes"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(state.join("app-lifecycle.lock").exists());
    assert!(state.join("app-manifest.toml").exists());
    assert_eq!(
        fs::read(f.0.join("home/demo/demo.conf")).unwrap(),
        b"managed"
    );
}

#[test]
fn stage41_batch_accepts_earlier_receipt_updates_inside_the_source_root() {
    for nested in [false, true] {
        let f = Fixture::new();
        let sources = stage41_sources(&f);
        let state = if nested {
            sources.join(".state")
        } else {
            f.0.join("state")
        };
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
        for domain in ["app", "shell", "sys"] {
            fs::write(state.join(format!("{domain}-lifecycle.lock")), "").unwrap();
        }
        let run = |args: &[&str]| {
            f.command()
                .env("SHINE_PRESETS", &sources)
                .env("SHINE_CONFIG_DIR", &state)
                .args(args)
                .output()
                .unwrap()
        };
        let install = run(&["install", "app/demo", "--yes"]);
        assert!(install.status.success(), "{install:?}");
        let before = fs::read(state.join("app-manifest.toml")).unwrap();
        fs::write(sources.join("app/demo/demo.conf"), "v2").unwrap();
        let upgraded = run(&["upgrade", "--yes"]);
        assert_eq!(fs::read(f.0.join("home/demo/demo.conf")).unwrap(), b"v2");
        assert_ne!(before, fs::read(state.join("app-manifest.toml")).unwrap());
        assert!(upgraded.status.success(), "nested={nested}: {upgraded:?}");
    }
}

#[test]
fn stage41_admin_wait_distinguishes_project_files_from_preset_and_overlay_inputs() {
    for (path, allowed) in [
        ("shine.config.toml", true),
        ("shine.env.toml", true),
        ("other/shine.env.toml", true),
        ("app/demo/demo.conf", false),
        ("app/demo/shine.env.toml", false),
        ("../manual/shine.env.toml", false),
    ] {
        stage41_admin_change(path, allowed, |file| {
            fs::write(
                file,
                if path == "shine.config.toml" {
                    "[broken"
                } else {
                    "KEY='PROJECT_VALUE_CANARY'"
                },
            )
            .unwrap();
        });
    }
}

#[cfg(unix)]
#[test]
fn stage41_unreadable_project_does_not_block_upgrade_compatibility_or_pull() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new();
    let upstream = stage41_sources(&f);
    let git = |args: &[&str]| {
        let output = f
            .configure(Command::new("git"))
            .current_dir(&upstream)
            .args([
                "-c",
                "user.name=Shine Tests",
                "-c",
                "user.email=shine@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
    };
    git(&["init"]);
    git(&["add", "app"]);
    git(&["commit", "-m", "initial"]);
    let sources = f.0.join("checkout");
    git(&["clone", ".", sources.to_str().unwrap()]);
    let state = f.0.join("state");
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let project = sources.join("shine.config.toml");
    fs::write(&project, "[broken").unwrap();
    fs::set_permissions(&project, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        fs::read(&project).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let run = |args: &[&str]| {
        let output = f
            .command()
            .current_dir(&sources)
            .env("SHINE_PRESETS", &sources)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        output
    };
    run(&["install", "app/demo", "--yes"]);
    let before = upgrade_tree_state(&state);
    let noop = run(&["upgrade", "--yes"]);
    assert!(String::from_utf8_lossy(&noop.stdout).contains("Nothing to upgrade."));
    assert_eq!(before, upgrade_tree_state(&state));
    let file = "app/demo/demo.conf";
    let dest = f.0.join("home/demo/demo.conf");
    fs::write(sources.join(file), "targeted").unwrap();
    run(&["upgrade", "app/demo", "--yes"]);
    assert_eq!(fs::read(&dest).unwrap(), b"targeted");
    fs::write(sources.join(file), "managed").unwrap();
    run(&["upgrade", "--yes"]);
    assert_eq!(fs::read(&dest).unwrap(), b"managed");
    fs::write(upstream.join(file), "pulled").unwrap();
    git(&["commit", "-am", "next"]);
    // Git still owns the clean-worktree precondition. The synthetic project
    // is local to this checkout and must stay outside the upstream change.
    let dirty = f.run_with_presets(&sources, &["upgrade", "--pull", "--yes"]);
    assert_failed_with(&dirty, "uncommitted changes");
    assert_eq!(fs::read(&dest).unwrap(), b"managed");
    fs::write(sources.join(".git/info/exclude"), "/shine.config.toml\n").unwrap();
    run(&["upgrade", "--pull", "--yes"]);
    assert_eq!(fs::read(&dest).unwrap(), b"pulled");
    fs::write(
        sources.join("app/demo/shine.toml"),
        "dest='~/demo'\n[[files]]\nsource='demo.conf'\n",
    )
    .unwrap();
    let legacy = f.run_with_presets(&sources, &["upgrade", "app/demo", "--yes"]);
    assert_failed_with(&legacy, "shine preset migrate");
    assert_eq!(fs::read(&dest).unwrap(), b"pulled");
    let migration = f.run_with_presets(&sources, &["preset", "migrate", "--dry-run"]);
    assert_failed_with(&migration, "shine.config.toml");
}

#[cfg(unix)]
#[test]
fn stage41_unreadable_project_does_not_block_capture_or_lock_recheck() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let deny_read = |path: PathBuf| {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            fs::read(&path).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    };
    let f = Fixture::new();
    let sources = stage41_sources(&f);
    fs::write(f.0.join("state/config.toml"), "schema_version=3\n").unwrap();
    let project = sources.join("shine.config.toml");
    fs::write(&project, "[broken").unwrap();
    deny_read(project);
    let output = f
        .command()
        .current_dir(&sources)
        .env("SHINE_PRESETS", &sources)
        .args(["install", "app/demo", "--yes"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read(f.0.join("home/demo/demo.conf")).unwrap(),
        b"managed"
    );
    for (path, allowed) in [
        ("shine.config.toml", true),
        ("shine.env.toml", true),
        ("other/shine.env.toml", true),
        ("app/demo/demo.conf", false),
        ("../manual/shine.env.toml", false),
    ] {
        stage41_admin_change(path, allowed, |file| {
            if !file.exists() {
                fs::write(&file, "KEY='PROJECT_VALUE_CANARY'").unwrap();
            }
            deny_read(file);
        });
    }
}

fn admin_wait_command(f: &Fixture, operation: &str) -> Command {
    let mut child = f.configure(Command::new(std::env::current_exe().unwrap()));
    child
        .args([
            "--exact",
            "stage41_admin_wait_requires_contention",
            "--nocapture",
        ])
        .env("SHINE_TEST_ADMIN_WAIT", operation);
    child
}

#[tokio::test(start_paused = true)]
async fn stage41_admin_wait_requires_contention() {
    use clap::Parser;
    use std::future::poll_fn;

    let Ok(operation) = std::env::var("SHINE_TEST_ADMIN_WAIT") else {
        // The same dispatch without a blocker must never signal a wait.
        let f = Fixture::new();
        let output = stage41_install_command(&f).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(!f.0.join("tmp/admin-waiting").exists());
        assert_eq!(
            fs::read(f.0.join("home/demo/demo.conf")).unwrap(),
            b"managed"
        );
        return;
    };

    let tmp = std::env::temp_dir();
    let root = tmp.parent().unwrap();
    assert_eq!(tmp, root.join("tmp"));
    assert_eq!(
        PathBuf::from(std::env::var_os("SHINE_CONFIG_DIR").unwrap()),
        root.join("state")
    );
    let args = match operation.as_str() {
        "install" => ["install", "app/demo", "--yes"],
        "app" | "sys" => [&operation, "recover", "--yes"],
        _ => panic!("unknown lock fixture"),
    };
    let cli = cli::commands::Cli::parse_from(std::iter::once("shine").chain(args));
    let mut dispatch = Box::pin(cli::dispatch::run(cli));
    // With a cached version, private state and no lifecycle probe racing
    // dispatch, only wait_for_lock's WouldBlock retries advance paused time.
    // Require a repeated wake so a single unrelated timer cannot signal readiness.
    let mut tick = tokio::time::Instant::now();
    let mut retries = 0;
    let result = poll_fn(|cx| {
        if retries < 2 && !tick.elapsed().is_zero() {
            let lock = fs::File::open(tmp.join("shine-admin.lockfile")).unwrap();
            assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
            retries += 1;
            tick = tokio::time::Instant::now();
            if retries == 2 {
                tokio::time::resume();
                fs::write(tmp.join("admin-waiting"), []).unwrap();
            }
        }
        dispatch.as_mut().poll(cx)
    })
    .await;
    if let Err(error) = result {
        if !error.is::<cli::output::ReportedCommandFailure>() {
            eprintln!("{}", cli::output::command_error(&error));
        }
        std::process::exit(1);
    }
}

fn during_admin_wait(
    f: &Fixture,
    domain: &str,
    command: &mut Command,
    change: impl FnOnce(),
) -> Output {
    use std::time::{Duration, Instant};
    let blocker = fs::File::create(f.0.join("tmp/shine-admin.lockfile")).unwrap();
    blocker.try_lock().unwrap();
    let probe = fs::File::create(f.0.join(format!("state/{domain}-lifecycle.lock"))).unwrap();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let waiting = f.0.join("tmp/admin-waiting");
    while !waiting.exists() {
        if Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            panic!(
                "missing admin lock wait: {:?}",
                child.wait_with_output().unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        probe.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    assert!(child.try_wait().unwrap().is_none());
    change();
    drop(blocker);
    child.wait_with_output().unwrap()
}

fn stage41_install_command(f: &Fixture) -> Command {
    let sources = stage41_sources(f);
    let state = f.0.join("state");
    fs::create_dir(sources.join("other")).unwrap();
    fs::create_dir(f.0.join("manual")).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='../manual'\n",
    )
    .unwrap();
    fs::write(f.0.join("manual/shine.env.toml"), "KEY='old'").unwrap();
    fs::write(sources.join("shine.config.toml"), "[env]\nKEY='project'").unwrap();
    let mut cmd = admin_wait_command(f, "install");
    cmd.current_dir(&sources).env("SHINE_PRESETS", &sources);
    cmd
}

fn stage41_admin_change(path: &str, allowed: bool, change: impl FnOnce(PathBuf)) {
    let f = Fixture::new();
    let state = f.0.join("state");
    let changed = f.0.join("sources").join(path);
    let output = during_admin_wait(&f, "app", &mut stage41_install_command(&f), || {
        change(changed.clone())
    });
    assert_eq!(output.status.success(), allowed, "{path}: {output:?}");
    if !allowed {
        let expected = if let Err(error) = fs::read(changed) {
            error.to_string()
        } else if path.starts_with("app/") {
            "preset source changed".to_owned()
        } else {
            "configuration changed".to_owned()
        };
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&expected),
            "{path}: {output:?}"
        );
    }
    assert!(!format!("{output:?}").contains("PROJECT_VALUE_CANARY"));
    assert_eq!(state.join("app-manifest.toml").exists(), allowed);
    assert!(!state.join("app-operation-journal.toml").exists());
    assert_eq!(
        fs::read(f.0.join("home/demo/demo.conf")).ok(),
        allowed.then(|| b"managed".to_vec())
    );
}

#[tokio::test]
async fn update_query_missing_sys_manifest_keeps_other_updates_visible() {
    let (fixture, os) = sys_shell_selection_fixture().await;
    let metadata = fixture
        .0
        .join("state/presets/sys")
        .join(&os)
        .join("shine.toml");
    write_sys_query_records(
        &fixture,
        &[(&os, "managed", true), (&os, "bootstrap-only", false)],
    );
    let receipt_path = fixture.0.join("state/sys-manifest.toml");
    let receipt = fs::read(&receipt_path).unwrap();
    let app = write_app_fixture(&fixture, "demo", "app", &["prefs"]);
    fixture.run_expect_code(&["app", "install", "demo", "--yes"], 0);
    fs::write(app.with_file_name("prefs"), "new contents").unwrap();
    fs::remove_file(&metadata).unwrap();
    for args in [
        &["update"][..],
        &["update", "--diff"],
        &["update", "--verbose"],
    ] {
        let out = fixture.run_expect_code(args, 0);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains("App Configs") && text.contains("demo"),
            "{text}"
        );
        assert!(
            text.contains("managed") && text.contains("preset missing; recorded entry preserved"),
            "{text}"
        );
        assert!(
            !text.contains("bootstrap-only") && !text.contains("Nothing to update."),
            "{text}"
        );
    }
    fs::write(metadata, "version = [").unwrap();
    let out = fixture.run_expect_code(&["update"], 1);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("invalid_sys_metadata")
            && String::from_utf8_lossy(&out.stdout).contains("check incomplete")
            && !String::from_utf8_lossy(&out.stdout).contains("Nothing to update"),
        "{out:?}"
    );
    assert_eq!(fs::read(receipt_path).unwrap(), receipt);
    assert_eq!(
        fs::read(fixture.0.join("home/app/prefs")).unwrap(),
        b"managed"
    );
}

#[test]
fn app_update_output_reports_installed_destination_conflicts() {
    let f = sys_output_fixture();
    write_app_fixture(&f, "demo", "old", &["settings"]);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    write_app_fixture(&f, "demo", "new", &["settings"]);
    let dest = f.0.join("home/new/settings");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, "private contents").unwrap();
    write_app_fixture(&f, "unused", "old", &["settings"]);
    for args in [vec!["update"], vec!["update", "--diff"]] {
        let stdout = String::from_utf8(f.run_expect_code(&args, 0).stdout).unwrap();
        assert!(
            stdout.contains("app/demo/settings") && stdout.contains("destination occupied"),
            "{stdout}"
        );
        for wrong in [
            "app/unused",
            "Nothing to update",
            "Run `shine upgrade",
            "private contents",
        ] {
            assert!(!stdout.contains(wrong), "{stdout}");
        }
    }
    // The blocked category has a pending sibling. Only unaffected upgrades can run.
    write_app_fixture(&f, "demo", "new", &["settings", "sibling"]);
    for category in ["alpha", "beta"] {
        let meta = write_app_fixture(&f, category, category, &["data"]);
        f.run_expect_code(&["app", "install", category, "--yes"], 0);
        fs::write(meta.with_file_name("data"), "changed").unwrap();
    }
    let stdout = String::from_utf8(f.run_expect_code(&["update", "--diff"], 0).stdout).unwrap();
    for category in ["alpha", "beta"] {
        assert!(
            stdout.contains(&format!("Run `shine upgrade app/{category}`")),
            "{stdout}"
        );
    }
    assert!(
        !stdout.contains("Run `shine upgrade`") && !stdout.contains("Run `shine upgrade app/demo`"),
        "{stdout}"
    );
    assert_eq!(fs::read(dest).unwrap(), b"private contents");
}

#[test]
fn app_update_output_matches_diffs_by_category_and_source() {
    let f = sys_output_fixture();
    for (category, sources) in [("first", vec!["one", "two"]), ("second", vec!["three"])] {
        let meta = write_app_fixture(&f, category, category, &sources);
        let text = fs::read_to_string(&meta)
            .unwrap()
            .replace("[[files]]", "[[files]]\ndisplay_name='Shared settings'");
        fs::write(&meta, format!("list_mode='files'\n{text}")).unwrap();
        f.run_expect_code(&["app", "install", category, "--yes"], 0);
        for source in sources {
            fs::write(meta.with_file_name(source), format!("changed-{source}\n")).unwrap();
        }
    }
    for args in [
        vec!["update", "--diff"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let stdout = String::from_utf8(f.run_expect_code(&args, 0).stdout).unwrap();
        let rows: Vec<_> = stdout.split("Shared settings").skip(1).collect();
        assert_eq!(rows.len(), 3, "{stdout}");
        for row in rows {
            let dest = row.lines().next().unwrap();
            let source = ["one", "two", "three"]
                .into_iter()
                .find(|name| dest.contains(name))
                .unwrap();
            assert_eq!(row.matches("--- Diff:").count(), 1, "{row}");
            assert!(row.contains(&format!("+changed-{source}")), "{row}");
        }
    }
}

#[test]
fn batch_upgrade_groups_changed_presets_and_finishes_with_one_result() {
    let f = sys_output_fixture();
    for category in ["alpha", "beta", "current"] {
        let metadata = write_app_fixture(&f, category, category, &["settings"]);
        f.run_expect_code(&["install", &format!("app/{category}"), "--yes"], 0);
        if category != "current" {
            fs::write(metadata.with_file_name("settings"), category).unwrap();
        }
    }
    let output = String::from_utf8(f.run_expect_code(&["upgrade", "--yes"], 0).stdout).unwrap();
    assert!(output.starts_with("Upgrade plan · 2 presets"), "{output}");
    for category in ["alpha", "beta"] {
        assert!(
            output.contains(&format!("  app/{category}\n    Update: settings")),
            "{output}"
        );
        assert_eq!(
            fs::read_to_string(f.0.join("home").join(category).join("settings")).unwrap(),
            category
        );
    }
    assert!(!output.contains("app/current"), "{output}");
    let (_, result) = output.split_once("Use --verbose for details.").unwrap();
    assert_eq!(
        result.split_whitespace().collect::<Vec<_>>(),
        ["Done", "2", "presets", "updated"]
    );
    assert_eq!(
        String::from_utf8(f.run_expect_code(&["upgrade"], 0).stdout)
            .unwrap()
            .trim(),
        "Nothing to upgrade."
    );
}

#[test]
fn batch_upgrade_keeps_an_unchanged_apps_environment_out_of_the_changed_preset() {
    let fixture = sys_output_fixture();
    let alpha = write_app_fixture(&fixture, "alpha", "alpha", &["settings"]);
    let beta = write_app_fixture(&fixture, "beta", "beta", &["settings"]);
    fs::write(
        &beta,
        "metadata_schema_version=2\ndest='~/beta'\n\
         [permissions]\nschema_version=1\nenvironment=[{name='BETA_PROFILE',sensitivity='plain'}]\n\
         [[files]]\nsource='settings'\ntransforms=['template']\n",
    )
    .unwrap();
    for target in ["app/alpha", "app/beta"] {
        fixture.run_expect_code(&["install", target, "--yes"], 0);
    }
    fs::write(alpha.with_file_name("settings"), "changed").unwrap();
    let output =
        String::from_utf8(fixture.run_expect_code(&["upgrade", "--yes"], 0).stdout).unwrap();
    let (preset, effects) = output
        .split_once("App Configs · planned effects")
        .expect(&output);
    assert!(preset.contains("Upgrade app/alpha"), "{output}");
    assert!(!preset.contains("BETA_PROFILE"), "{output}");
    assert!(
        effects.contains("Environment variable (plain): BETA_PROFILE"),
        "{output}"
    );

    fs::write(beta.with_file_name("settings"), "changed").unwrap();
    let targeted = String::from_utf8(
        fixture
            .run_expect_code(&["upgrade", "app/beta", "--yes"], 0)
            .stdout,
    )
    .unwrap();
    assert!(targeted.contains("Upgrade app/beta"), "{targeted}");
    assert!(
        targeted.contains("Environment variable (plain): BETA_PROFILE"),
        "{targeted}"
    );
    assert!(
        !targeted.contains("App Configs · planned effects"),
        "{targeted}"
    );
}

#[test]
fn app_update_output_counts_files_named_like_cache_operations() {
    let f = sys_output_fixture();
    let meta = write_app_fixture(&f, "demo", "demo", &["purge"]);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    for (args, content) in [
        (vec!["upgrade", "app/demo", "--yes"], "one"),
        (vec!["upgrade", "--yes"], "two"),
    ] {
        fs::write(meta.with_file_name("purge"), content).unwrap();
        let stdout = String::from_utf8(f.run_expect_code(&args, 0).stdout).unwrap();
        assert!(
            stdout
                .lines()
                .any(|line| line.starts_with("Done") && line.ends_with("1 preset updated")),
            "{stdout}"
        );
        assert_eq!(
            fs::read_to_string(f.0.join("home/demo/purge")).unwrap(),
            content
        );
    }
}

fn configure_app_strategy(f: &Fixture, json: bool) {
    let meta = write_app_fixture(f, "demo", "demo", &["data"]);
    if json {
        let mut body = fs::read_to_string(&meta).unwrap();
        body.push_str(
            "install_mode='json-merge'\nmanaged_keys=['key']\nrestart_hint='Restart demo'\n",
        );
        fs::write(&meta, body).unwrap();
    }
    fs::write(meta.with_file_name("data"), b"{\n  \"key\": 1\n}\n").unwrap();
}

#[test]
fn app_backup_removal_requires_both_paths_and_preserves_the_receipt_for_retry() {
    for prune in [false, true] {
        for missing_backup in [false, true] {
            let f = Fixture::new();
            let dest = f.0.join("home/demo/data");
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(&dest, b"original").unwrap();
            configure_app_strategy(&f, false);
            f.run_expect_code(&["install", "app/demo", "--yes"], 0);
            let backup = dest.with_file_name("data.shine.bak");
            let manifest = f.0.join("state/app-manifest.toml");
            let receipt = fs::read(&manifest).unwrap();
            let (missing, remaining) = if missing_backup {
                (&backup, &dest)
            } else {
                (&dest, &backup)
            };
            let bytes = fs::read(missing).unwrap();
            let preserved = fs::read(remaining).unwrap();
            fs::remove_file(missing).unwrap();
            let args = if prune {
                write_app_fixture(&f, "demo", "demo", &["other"]);
                ["upgrade", "app/demo", "--prune-stale", "--yes"]
            } else {
                ["uninstall", "app/demo", "--force", "--yes"]
            };
            let blocked = f.run_expect_code(&args, 1);
            assert_stderr_contains(&blocked, "Backup restoration requires");
            assert_eq!(fs::read(&manifest).unwrap(), receipt);
            assert_eq!(fs::read(remaining).unwrap(), preserved);
            assert!(!missing.exists());
            fs::write(missing, bytes).unwrap();
            f.run_expect_code(&args, 0);
            assert_eq!(fs::read(&dest).unwrap(), b"original");
            assert!(!backup.exists());
        }
    }
}

#[test]
fn app_static_move_with_strategy_change_stops_before_writing_either_path() {
    for old_json in [false, true] {
        let f = Fixture::new();
        configure_app_strategy(&f, old_json);
        let dest = f.0.join("home/demo/data");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, br#"{"user":true}"#).unwrap();
        f.run_expect_code(&["install", "app/demo", "--yes"], 0);
        let manifest = f.0.join("state/app-manifest.toml");
        let receipt = fs::read(&manifest).unwrap();
        let contents = fs::read(&dest).unwrap();
        configure_app_strategy(&f, !old_json);
        let meta = f.0.join("state/presets/app/demo/shine.toml");
        fs::write(
            &meta,
            fs::read_to_string(&meta)
                .unwrap()
                .replace("~/demo", "~/new"),
        )
        .unwrap();
        let output = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 1);
        assert!(String::from_utf8_lossy(&output.stderr).contains("relocation action"));
        assert_eq!(fs::read(&manifest).unwrap(), receipt);
        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(!f.0.join("home/new/data").exists());
        if !old_json {
            assert_eq!(
                fs::read(dest.with_file_name("data.shine.bak")).unwrap(),
                br#"{"user":true}"#
            );
        }
    }
}

fn configure_app_json_keys(f: &Fixture, keys: &[&str]) {
    configure_json_category(f, "demo", keys);
}

fn configure_json_category(f: &Fixture, name: &str, keys: &[&str]) {
    let meta = write_app_fixture(f, name, name, &["data"]);
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        format!("{base}install_mode='json-merge'\nmanaged_keys={keys:?}\n"),
    )
    .unwrap();
    fs::write(meta.with_file_name("data"), br#"{"a":1,"b":2}"#).unwrap();
}

fn install_demo_with_key_a(f: &Fixture) -> PathBuf {
    configure_app_json_keys(f, &["a"]);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    f.0.join("home/demo/data")
}

#[test]
fn app_json_receipt_only_changes_preview_without_artifact_hints() {
    for operation in ["install", "upgrade"] {
        let f = Fixture::with_cached_version();
        let dest = install_demo_with_key_a(&f);
        let original = br#"{ "a":1, "fontSize":19 }"#;
        fs::write(&dest, original).unwrap();
        configure_app_json_keys(&f, &["a", "fontSize"]);
        let meta = f.0.join("state/presets/app/demo/shine.toml");
        let base = fs::read_to_string(&meta).unwrap();
        fs::write(
            &meta,
            format!("{base}[permissions]\nschema_version=2\nopaque_code='unrestricted'\n[artifact]\nscript='build.ts'\n"),
        )
        .unwrap();
        fs::write(meta.with_file_name("build.ts"), "// manual artifact").unwrap();
        let source = meta.with_file_name("data");
        fs::write(&source, br#"{"a":1,"fontSize":14}"#).unwrap();
        let run = |args: &[&str]| String::from_utf8(f.run_expect_code(args, 0).stdout).unwrap();
        let before = app_receipts(&f);
        if operation == "install" {
            let preview = run(&["install", "app/demo", "--dry-run"]);
            assert!(
                preview.contains("would update installation record"),
                "{preview}"
            );
            assert!(!preview.contains("would install"), "{preview}");
            let diff = run(&["update", "app/demo/data", "--diff"]);
            assert!(
                diff.lines()
                    .any(|line| line.contains("personal") && line.contains("fontSize")),
                "{diff}"
            );
            assert_eq!(app_receipts(&f), before);
        }
        let apply = || run(&[operation, "app/demo", "--yes"]);
        let out = apply();
        assert!(!out.contains("managed files changed"), "{out}");
        assert_ne!(app_receipts(&f), before);
        assert_eq!(fs::read(dest).unwrap(), original);
        fs::write(source, br#"{"a":2,"fontSize":14}"#).unwrap();
        let out = apply();
        assert_eq!(out.matches("managed files changed").count(), 1, "{out}");
    }
}

#[cfg(unix)]
#[test]
fn dangling_json_blocks_the_entire_upgrade_before_sibling_writes() {
    let f = Fixture::with_cached_version();
    let meta = write_app_fixture(&f, "demo", "demo", &["a", "b.json"]);
    let json = meta.with_file_name("b.json");
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        format!("{base}install_mode='json-merge'\nmanaged_keys=['k']\n"),
    )
    .unwrap();
    fs::write(&json, br#"{"k":1}"#).unwrap();
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let before = app_receipts(&f);
    let dir = f.0.join("home/demo");
    let link = dir.join("b.json");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("missing", &link).unwrap();
    fs::write(meta.with_file_name("a"), "new").unwrap();
    fs::write(&json, br#"{"k":2}"#).unwrap();
    let info = f.run_expect_code(&["app", "info", "demo"], 0);
    assert_stdout_contains(&info, "destination blocked");
    for args in [
        &["upgrade", "app/demo", "--yes"][..],
        &["install", "app/demo", "--yes"],
        &["install", "app/demo", "--replace-managed", "--yes"],
        &["install", "app/demo", "--dry-run"],
    ] {
        let out = f.run_expect_code(args, 1);
        assert_stderr_contains(&out, "App JSON merge blocked");
    }
    fs::remove_file(json).unwrap();
    write_app_fixture(&f, "demo", "demo", &["a"]);
    fs::write(meta.with_file_name("a"), "new").unwrap();
    let out = f.run_expect_code(&["upgrade", "app/demo", "--prune-stale", "--yes"], 1);
    assert_stderr_contains(&out, "App JSON merge blocked");
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"managed");
    assert_eq!(app_receipts(&f), before);
    assert_eq!(
        fs::read_link(&link).unwrap(),
        std::path::Path::new("missing")
    );
    assert!(!dir.join("missing").exists());
}

#[test]
fn app_json_precision_preserves_personal_values_and_guards_edited_keys() {
    let f = Fixture::new();
    configure_app_json_keys(&f, &["a"]);
    let source = f.0.join("state/presets/app/demo/data");
    let dest = f.0.join("home/demo/data");
    let receipt = f.0.join("state/app-manifest.toml");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(
        &dest,
        br#"{"mine":[121.55634378118731,18446744073709551619]}"#,
    )
    .unwrap();
    fs::write(&source, br#"{"a":18446744073709551617}"#).unwrap();
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let installed = fs::read_to_string(&dest).unwrap();
    assert!(installed.contains("18446744073709551617"));
    let edited = installed.replace("18446744073709551617", "18446744073709551618");
    fs::write(&dest, &edited).unwrap();
    let saved = fs::read(&receipt).unwrap();
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 1);
    assert_eq!(fs::read_to_string(&dest).unwrap(), edited);
    assert_eq!(fs::read(&receipt).unwrap(), saved);

    fs::write(&dest, installed).unwrap();
    fs::write(&source, br#"{"a":18446744073709551618}"#).unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read_to_string(&dest).unwrap(), edited);
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    let remaining = fs::read_to_string(dest).unwrap();
    assert!(!remaining.contains("\"a\""));
    assert!(remaining.contains("121.55634378118731"));
    assert!(remaining.contains("18446744073709551619"));
}

#[test]
fn app_json_expansion_remembers_personal_keys_even_when_values_match() {
    for (existing, force) in [(18, false), (14, true)] {
        let f = Fixture::new();
        let dest = install_demo_with_key_a(&f);
        configure_app_json_keys(&f, &["a", "b"]);
        fs::write(
            f.0.join("state/presets/app/demo/data"),
            br#"{"a":2,"b":14}"#,
        )
        .unwrap();
        let read =
            || serde_json::from_slice::<serde_json::Value>(&fs::read(&dest).unwrap()).unwrap();
        let original = serde_json::json!({"a":if force { 9 } else { 1 }, "b":existing, "private":"test-secret"});
        fs::write(&dest, original.to_string()).unwrap();
        let args = if force {
            vec!["install", "app/demo", "--replace-managed", "--yes"]
        } else {
            vec!["upgrade", "app/demo", "--yes"]
        };
        let out = f.run_expect_code(&args, 0);
        assert_stdout_contains(&out, "keep personal setting b");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("test-secret"));
        assert_eq!(
            read(),
            serde_json::json!({"a":2,"b":existing,"private":"test-secret"})
        );
        let info = f.run_expect_code(&["app", "info", "demo"], 0);
        let info = String::from_utf8_lossy(&info.stdout);
        assert!(
            info.contains("up to date") && info.contains("Personal (kept on uninstall): b"),
            "{info}"
        );
        assert!(info.contains("shine upgrade app/demo --review-keys"));
        let no_terminal = f.run_expect_code(&["upgrade", "app/demo", "--review-keys"], 1);
        assert!(
            String::from_utf8_lossy(&no_terminal.stderr)
                .contains("requires an interactive terminal")
        );
        let retry = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
        assert!(!String::from_utf8_lossy(&retry.stdout).contains("keep personal setting"));
        // Absence after opting out is also personal.
        let mut edited = read();
        edited.as_object_mut().unwrap().remove("b");
        fs::write(&dest, edited.to_string()).unwrap();
        f.run_expect_code(&["install", "app/demo", "--replace-managed", "--yes"], 0);
        assert!(read().get("b").is_none());
        edited["b"] = existing.into();
        fs::write(&dest, edited.to_string()).unwrap();
        f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
        let expected = serde_json::json!({"b":existing,"private":"test-secret"});
        assert_eq!(read(), expected);
    }
}

fn add_auto_gate(meta: &std::path::Path) {
    let base = fs::read_to_string(meta).unwrap();
    fs::write(meta.with_file_name("gen.sh"), "exit 1").unwrap();
    fs::write(meta, format!("{base}generator={{script='gen.sh',when_env='GATE',auto=true,env=[{{source='GATE',sensitivity='plain'}}]}}\n[permissions]\nschema_version=2\nopaque_code='unrestricted'\n")).unwrap();
}

#[test]
fn missing_auto_trigger_remembers_decline_and_rechecks_explicit_adoption() {
    for (fallback, generated, adopt) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        if adopt && !cfg!(unix) {
            continue;
        }
        let f = Fixture::with_cached_version();
        let meta = f.0.join("state/presets/app/demo/shine.toml");
        let configure = |keys: &[&str]| {
            configure_app_json_keys(&f, keys);
            add_auto_gate(&meta);
            if !generated {
                fs::write(meta.with_file_name("side"), b"side").unwrap();
                fs::write(
                    &meta,
                    fs::read_to_string(&meta).unwrap() + "[[files]]\nsource='side'\n",
                )
                .unwrap();
            }
        };
        configure_app_json_keys(&f, &["a"]);
        if fallback {
            add_auto_gate(&meta);
        }
        f.run_expect_code(&["install", "app/demo", "--yes"], 0);
        let mut history = app_receipts(&f);
        assert!(!history.entries[0].uses_env, "GATE is absent at install");
        if generated {
            // Start the review with a prior successful generation, not the fallback.
            history.entries[0].uses_env = true;
            fs::write(
                f.0.join("state/app-manifest.toml"),
                toml::to_string(&history).unwrap(),
            )
            .unwrap();
        }
        let previous = app_receipts(&f).entries.remove(0);
        assert_eq!(previous.uses_env, generated);
        configure(&["a", "b"]);
        let path = &previous.destination;
        let original = br#"{"a":1,"b":18}"#;
        fs::write(path, original).unwrap();
        fs::write(meta.with_file_name("data"), br#"{"a":3,"b":2}"#).unwrap();
        let check = f.run_expect_code(&["update", "app/demo", "--run-generators", "--diff"], 0);
        let check = combined_output(&check);
        assert_eq!(
            check.contains("missing trigger input"),
            generated,
            "{check}"
        );
        if !generated {
            assert_stdout_contains(
                &f.run_expect_code(&["app", "info", "demo"], 0),
                "update available",
            );
            assert!(
                check.contains(r#""a": 3"#) && !check.contains(r#""b": 2"#),
                "{check}"
            );
            f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap(),
                serde_json::json!({"a":3,"b":18})
            );
            fs::remove_file(path).unwrap();
            configure(&["b"]);
            let info = combined_output(
                &f.run_expect_code(&["app", "info", "demo", "--run-generators"], 0),
            );
            assert!(
                info.contains("only the installation record")
                    && !info.contains("missing on disk")
                    && !info.contains("Configure GATE")
                    && !info.contains("shine install"),
                "{info}"
            );
            assert_stderr_contains(
                &f.run_expect_code(&["install", "app/demo", "--dry-run"], 1),
                "shine upgrade",
            );
            let side = path.with_file_name("side");
            fs::remove_file(&side).unwrap();
            let mixed = combined_output(&f.run_expect_code(&["app", "info", "demo"], 0));
            assert!(
                mixed.contains("only the installation record")
                    && mixed.contains("missing on disk")
                    && mixed.contains("shine upgrade app/demo`")
                    && !mixed.contains("shine install"),
                "{mixed}"
            );
            f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
            assert!(!path.exists());
            assert_eq!(fs::read(side).unwrap(), b"side");
        } else if adopt {
            #[cfg(unix)]
            {
                let mut chosen = false;
                let (status, text, approved) =
                    run_json_review(&f, &["upgrade", "app/demo"], true, |text| {
                        if !chosen && text.contains("Cancel this upgrade") {
                            chosen = true;
                            return Some(b"j\r");
                        }
                        None
                    });
                assert!(chosen && approved && status.success(), "{text}");
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap(),
                    serde_json::json!({"a":3,"b":2})
                );
            }
        } else {
            let args = ["upgrade", "app/demo", "--yes"];
            assert_stdout_contains(&f.run_expect_code(&args, 0), "keep personal setting b");
            assert_eq!(fs::read(path).unwrap(), original);
            let mut expected = previous.clone();
            let shine_core::install::AppInstallStrategy::JsonMerge { personal_keys, .. } =
                &mut expected.install_strategy
            else {
                unreachable!()
            };
            personal_keys.insert("b".into());
            assert_eq!(app_receipts(&f).entries, [expected]);
            assert!(
                !combined_output(&f.run_expect_code(&args, 0)).contains("keep personal setting")
            );
        }
    }
}

#[cfg(unix)]
fn run_json_review(
    fixture: &Fixture,
    args: &[&str],
    confirm_plan: bool,
    answer: impl FnMut(&str) -> Option<&'static [u8]>,
) -> (std::process::ExitStatus, String, bool) {
    let mut cmd = fixture.command();
    cmd.args(args);
    run_terminal_review(cmd, confirm_plan, answer)
}

#[cfg(unix)]
fn run_terminal_review(
    cmd: Command,
    confirm_plan: bool,
    mut answer: impl FnMut(&str) -> Option<&'static [u8]>,
) -> (std::process::ExitStatus, String, bool) {
    run_terminal_review_with_pid(cmd, confirm_plan, |text, _| answer(text))
}

#[cfg(unix)]
fn run_terminal_review_with_pid(
    mut cmd: Command,
    confirm_plan: bool,
    mut answer: impl FnMut(&str, u32) -> Option<&'static [u8]>,
) -> (std::process::ExitStatus, String, bool) {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let (mut master, slave) = test_pty();
    // Dialoguer reads from terminal stdin. Leave the PTY unassigned to the
    // child's session, and keep the slave open to drain final output on macOS.
    cmd.env("TERM", "xterm")
        .env("NO_COLOR", "1")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    assert_eq!(
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) },
        0
    );
    let mut child = cmd.spawn().unwrap();
    drop(cmd);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut transcript = Vec::new();
    let mut approved = false;
    let status = loop {
        let status = child.try_wait().unwrap();
        match master.read_to_end(&mut transcript) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("PTY read failed: {e}"),
        }
        if let Some(status) = status {
            break status;
        }
        let output = String::from_utf8_lossy(&transcript);
        if let Some(input) = answer(&output, child.id()) {
            master.write_all(input).unwrap();
        } else if !approved && output.contains("Apply this upgrade?") {
            master
                .write_all(if confirm_plan { b"y" } else { b"n" })
                .unwrap();
            approved = true;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("terminal prompt timed out: {output}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(slave);
    (
        status,
        String::from_utf8_lossy(&transcript).into_owned(),
        approved && confirm_plan,
    )
}

#[cfg(unix)]
#[test]
fn app_json_upgrade_terminal_keeps_adopts_or_cancels_before_applying() {
    for (key, saved, current, selection, expected) in [
        ("fontSize", false, 18, b"\r".as_slice(), Some(18)),
        ("fontSize", false, 18, b"j\r", Some(14)),
        ("fontSize", false, 18, b"jj\r", None),
        ("API_TOKEN", false, 18, b"jj\r", None),
        ("fontSize", true, 18, b"j\r", Some(14)),
        ("fontSize", true, 14, b"j\r", Some(14)),
        ("fontSize", true, 18, b"\r", Some(18)),
        ("fontSize", true, 18, b"jj\r", None),
        // An application edits its setting after display, before an explicit adoption.
        ("fontSize", true, 18, b"j\r", None),
    ] {
        let f = Fixture::new();
        let destination = install_demo_with_key_a(&f);
        configure_app_json_keys(&f, &["a", key]);
        fs::write(
            f.0.join("state/presets/app/demo/data"),
            serde_json::json!({"a":2,(key):14}).to_string(),
        )
        .unwrap();
        fs::write(
            &destination,
            serde_json::json!({"a":1,(key):current}).to_string(),
        )
        .unwrap();
        let global = saved && current == 14;
        if global {
            // A formerly personal key no longer declared by the preset must not be offered.
            configure_app_json_keys(&f, &["a", key, "retired"]);
            fs::write(
                f.0.join("state/presets/app/demo/data"),
                serde_json::json!({"a":2,(key):14,"retired":0}).to_string(),
            )
            .unwrap();
            fs::write(
                &destination,
                serde_json::json!({"a":1,(key):current,"retired":1}).to_string(),
            )
            .unwrap();
        }
        if saved {
            f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
            if global {
                configure_app_json_keys(&f, &["a", key]);
                fs::write(
                    f.0.join("state/presets/app/demo/data"),
                    serde_json::json!({"a":2,(key):14}).to_string(),
                )
                .unwrap();
                fs::write(
                    &destination,
                    serde_json::json!({"a":2,(key):current}).to_string(),
                )
                .unwrap();
            }
            let quiet = f.run_expect_code(&["upgrade", "app/demo"], 0);
            assert!(String::from_utf8_lossy(&quiet.stdout).contains("Nothing to upgrade."));
        }
        let receipt = f.0.join("state/app-manifest.toml");
        let previous = fs::read(&receipt).unwrap();
        let previous_mtime = fs::metadata(&receipt).unwrap().modified().unwrap();
        let edit_during_review = expected.is_none() && selection == b"j\r";
        let lock = f.0.join("state/app-lifecycle.lock");
        if saved && selection == b"\r" {
            fs::remove_file(&lock).unwrap();
        }
        let mut args = vec!["upgrade"];
        if !global {
            args.push("app/demo");
        }
        if saved {
            args.push("--review-keys");
        }
        let mut chosen = false;
        let (status, transcript, approved) = run_json_review(&f, &args, true, |output| {
            if !chosen && output.contains("Cancel this upgrade") {
                assert!(output.contains("How should Shine handle"));
                assert_eq!(
                    output.contains("was previously kept as a personal setting"),
                    saved
                );
                if key == "API_TOKEN" {
                    assert!(!output.contains("18") && !output.contains("14"), "{output}");
                } else if current == 14 {
                    assert!(
                        output.contains("Your current value and the preset value are both 14.")
                    );
                } else {
                    assert!(output.contains("Your current value is 18. The preset suggests 14."));
                }
                if edit_during_review {
                    fs::write(
                        &destination,
                        serde_json::json!({"a":2,(key):19}).to_string(),
                    )
                    .unwrap();
                }
                chosen = true;
                return Some(selection);
            }
            None
        });
        assert!(chosen, "{}", transcript);
        assert_eq!(status.success(), expected.is_some(), "{}", transcript);
        let read = || {
            serde_json::from_slice::<serde_json::Value>(&fs::read(&destination).unwrap()).unwrap()
        };
        if let Some(size) = expected {
            assert_eq!(approved, !saved || selection == b"j\r");
            assert_eq!(read(), serde_json::json!({"a":2,(key):size}));
            if saved && selection == b"\r" {
                assert!(!lock.exists(), "{transcript}");
                assert_eq!(fs::read(&receipt).unwrap(), previous);
                assert_eq!(
                    fs::metadata(&receipt).unwrap().modified().unwrap(),
                    previous_mtime
                );
            }
            f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
            assert_eq!(
                read().get(key).and_then(|v| v.as_i64()),
                (selection == b"\r").then_some(current)
            );
        } else {
            if edit_during_review {
                assert!(transcript.contains("changed during JSON ownership review"));
            }
            assert!(!approved);
            assert_eq!(fs::read(&receipt).unwrap(), previous);
            assert_eq!(
                read(),
                serde_json::json!({"a":if saved { 2 } else { 1 },(key):if edit_during_review {19} else {current}})
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn app_json_multi_file_review_groups_choices_and_cancels_the_whole_upgrade() {
    let f = Fixture::new();
    let preset = f.0.join("state/presets/app/demo");
    let destination = f.0.join("home/demo");
    fs::create_dir_all(&preset).unwrap();
    let definitions = [
        (
            "appearance.json",
            "['theme', 'fontSize', 'lineHeight']",
            r#"{"theme":2,"fontSize":14,"lineHeight":1.5}"#,
            r#"{"theme":1,"fontSize":18,"lineHeight":1.5}"#,
        ),
        (
            "editor.json",
            "['theme', 'API_TOKEN', 'tabSize']",
            r#"{"theme":2,"API_TOKEN":735192,"tabSize":2}"#,
            r#"{"theme":1,"API_TOKEN":319527,"tabSize":4}"#,
        ),
    ];
    let configure = |expanded: bool| {
        let mut metadata = "metadata_schema_version=2\ndest='~/demo'\n".to_owned();
        for (file, keys, new, _) in definitions {
            let managed = if expanded { keys } else { "['theme']" };
            metadata.push_str(&format!(
                "[[files]]\nsource='{file}'\ninstall_mode='json-merge'\nmanaged_keys={managed}\n"
            ));
            fs::write(
                preset.join(file),
                if expanded { new } else { r#"{"theme":1}"# },
            )
            .unwrap();
        }
        fs::write(preset.join("shine.toml"), metadata).unwrap();
    };
    configure(false);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    for (file, _, _, personal) in definitions {
        fs::write(destination.join(file), personal).unwrap();
    }
    configure(true);
    let manifest = f.0.join("state/app-manifest.toml");
    let previous = fs::read(&manifest).unwrap();
    let pages = [
        "appearance.json / fontSize",
        "appearance.json / lineHeight",
        "editor.json / API_TOKEN",
        "editor.json / tabSize",
    ];
    for cancel in [true, false] {
        let mut answered = 0;
        let (status, output, approved) =
            run_json_review(&f, &["upgrade", "app/demo"], true, |output| {
                let page = pages.get(answered)?;
                let header = format!("[{}/4] {page}", answered + 1);
                let (_, menu) = output.split_once(&header)?;
                if !menu.contains("Cancel this upgrade") {
                    return None;
                }
                answered += 1;
                match answered {
                    1 => Some(b"\r"),
                    3 if cancel => Some(b"jj\r"),
                    _ => Some(b"j\r"),
                }
            });
        assert!(
            !output.contains("735192") && !output.contains("319527"),
            "{output}"
        );
        assert!(
            output.contains("4 settings you've already configured across 2 files"),
            "{output}"
        );
        assert_eq!(status.success(), !cancel, "{output}");
        assert_eq!(approved, !cancel);
        if cancel {
            assert_eq!(answered, 3, "{output}");
            assert_eq!(fs::read(&manifest).unwrap(), previous);
            for (file, _, _, personal) in definitions {
                assert_eq!(
                    fs::read_to_string(destination.join(file)).unwrap(),
                    personal
                );
            }
        } else {
            assert_eq!(answered, 4);
            let (summary, _) = output.split_once("Apply this upgrade?").unwrap();
            let (_, summary) = summary.split_once("Settings kept on uninstall").unwrap();
            let (kept, managed) = summary
                .split_once("Settings Shine will manage and remove on uninstall")
                .unwrap();
            assert!(kept.contains("appearance.json / fontSize  Keep 18"));
            assert!(managed.contains(
                "appearance.json / lineHeight  Keep 1.5 and transfer ownership to Shine"
            ));
            assert!(managed.contains("editor.json / API_TOKEN  Use the preset setting"));
            assert!(managed.contains("editor.json / tabSize  Change 4 to 2"));
        }
    }
}

#[test]
fn app_copy_requires_interactive_review_to_cancel_saved_personal_keys() {
    let f = Fixture::new();
    let dest = install_demo_with_key_a(&f);
    fs::write(&dest, br#"{"a":1,"b":9}"#).unwrap();
    configure_app_json_keys(&f, &["a", "b"]);
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let receipt = fs::read(&manifest).unwrap();
    let metadata = write_app_fixture(&f, "demo", "demo", &["data"]);
    fs::write(metadata.with_file_name("data"), br#"{"a":1,"b":2}"#).unwrap();
    for current in [Some(br#"{"a":1}"#.as_slice()), None] {
        if let Some(bytes) = current {
            fs::write(&dest, bytes).unwrap();
        } else {
            fs::remove_file(&dest).unwrap();
        }
        for args in [
            vec!["upgrade", "app/demo", "--yes"],
            vec!["install", "app/demo", "--yes", "--replace-managed"],
            vec!["upgrade", "app/demo"],
        ] {
            let out = f.run_expect_code(&args, 1);
            assert_stderr_contains(&out, "saved personal");
            assert_eq!(fs::read(&manifest).unwrap(), receipt);
            assert_eq!(fs::read(&dest).ok().as_deref(), current);
        }
    }

    #[cfg(unix)]
    {
        let source = b"{ \"a\":1, \"b\":2, \"new\":true }\n";
        fs::write(metadata.with_file_name("data"), source).unwrap();
        fs::write(&dest, br#"{"a":1,"extra":3}"#).unwrap();
        let (status, output, _) = run_json_review(&f, &["upgrade", "app/demo"], false, |_| None);
        assert!(
            !status.success() && !output.contains("Apply this upgrade?"),
            "{output}"
        );
        assert_eq!(fs::read(&manifest).unwrap(), receipt);

        fs::write(&dest, br#"{"a":1}"#).unwrap();
        for confirm in [false, true] {
            let (status, output, _) =
                run_json_review(&f, &["upgrade", "app/demo"], confirm, |_| None);
            let (review, _) = output.split_once("Apply this upgrade?").expect(&output);
            assert!(
                review.contains("switch from JSON merge to whole-file copy"),
                "{review}"
            );
            assert!(
                review.contains("Uninstall will delete the entire file"),
                "{review}"
            );
            assert!(
                review.contains("Saved personal choices removed: b"),
                "{review}"
            );
            assert!(!review.contains("How should Shine handle"));
            assert_eq!(status.success(), confirm, "{output}");
            if !confirm {
                assert_eq!(fs::read(&manifest).unwrap(), receipt);
                assert_eq!(fs::read(&dest).unwrap(), br#"{"a":1}"#);
            }
        }
        assert_eq!(fs::read(&dest).unwrap(), source);
        let saved = app_receipts(&f);
        assert_eq!(
            saved.entries[0].install_strategy,
            shine_core::install::AppInstallStrategy::Copy
        );
        f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
        assert!(!dest.exists());
    }
}

#[test]
fn app_personal_only_receipt_preserves_absence_on_reinstall_and_upgrade() {
    let f = Fixture::new();
    let dest = install_demo_with_key_a(&f);
    configure_app_json_keys(&f, &["b"]);
    fs::write(&dest, br#"{"a":1,"b":9}"#).unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    fs::remove_file(&dest).unwrap();
    let manifest = f.0.join("state/app-manifest.toml");
    let receipt = fs::read(&manifest).unwrap();
    let info = f.run_expect_code(&["app", "info", "demo"], 0);
    assert_stdout_contains(&info, "up to date");
    let up = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert!(String::from_utf8_lossy(&up.stdout).contains("Nothing to upgrade"));
    f.run_expect_code(&["install", "app/demo", "--replace-managed", "--yes"], 0);
    assert!(!dest.exists());
    assert_eq!(fs::read(manifest).unwrap(), receipt);
    configure_app_json_keys(&f, &["a", "b"]);
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(dest).unwrap()).unwrap(),
        serde_json::json!({"a":1})
    );
}

#[test]
fn personal_json_preview_and_relocation_skip_unused_template() {
    for keep_old_file in [false, true] {
        let f = Fixture::new();
        let old = install_demo_with_key_a(&f);
        fs::write(&old, br#"{"a":1,"b":9}"#).unwrap();
        configure_app_json_keys(&f, &["b"]);
        f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
        let personal = b"{   \"b\": 9 }";
        if keep_old_file {
            fs::write(&old, personal).unwrap();
        } else {
            fs::remove_file(&old).unwrap();
        }
        let preset = f.0.join("state/presets/app/demo");
        let meta = preset.join("shine.toml");
        let data = format!(
            "{}transforms=['template']\n",
            fs::read_to_string(&meta).unwrap()
        );
        fs::write(&meta, &data).unwrap();
        fs::write(preset.join("data"), br#"{"b":"@@UNCONFIGURED_SETTING@@"}"#).unwrap();
        let info = f.run_expect_code(&["app", "info", "demo"], 0);
        assert!(String::from_utf8_lossy(&info.stdout).contains("up to date"));
        f.run_expect_code(
            &["install", "app/demo", "--replace-managed", "--dry-run"],
            0,
        );
        fs::write(&meta, data.replace("~/demo", "~/moved")).unwrap();
        f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
        let target = f.0.join("home/moved/data");
        let saved = app_receipts(&f);
        assert!(saved.entries[0].destination.ends_with("moved/data"));
        assert!(!target.exists());
        assert_eq!(
            fs::read(&old).ok().as_deref(),
            keep_old_file.then_some(personal.as_slice())
        );
        f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
        assert!(!target.exists());
    }
}

#[test]
fn newly_personal_json_preview_skips_unneeded_template_before_upgrade() {
    for auto in [false, true] {
        let f = Fixture::new();
        let dest = install_demo_with_key_a(&f);
        let current = br#"{"a":1,"b":9}"#;
        fs::write(&dest, current).unwrap();
        configure_app_json_keys(&f, &["b"]);
        let meta = f.0.join("state/presets/app/demo/shine.toml");
        fs::write(
            &meta,
            fs::read_to_string(&meta).unwrap() + "transforms=['template']\n",
        )
        .unwrap();
        fs::write(
            meta.with_file_name("data"),
            br#"{"b":"@@UNCONFIGURED_SETTING@@"}"#,
        )
        .unwrap();
        if auto {
            add_auto_gate(&meta);
            let base = fs::read_to_string(&meta).unwrap();
            fs::write(
                &meta,
                base.replace(r#"managed_keys=["b"]"#, r#"managed_keys=["a","b"]"#),
            )
            .unwrap();
            fs::write(&dest, br#"{"a":9,"b":18}"#).unwrap();
            assert_stdout_contains(
                &f.run_expect_code(&["app", "info", "demo"], 0),
                "user modified",
            );
            assert_stdout_contains(
                &f.run_expect_code(&["update", "app/demo", "--run-generators"], 0),
                "Local changes preserved",
            );
            fs::write(&dest, current).unwrap();
            fs::write(&meta, base).unwrap();
        }
        for args in [
            vec!["app", "info", "demo"],
            vec!["update", "app/demo"],
            vec!["update", "app/demo", "--run-generators"],
        ] {
            f.run_expect_code(&args, 0);
            assert_eq!(fs::read(&dest).unwrap(), current);
        }
        f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
        let object: serde_json::Value = serde_json::from_slice(&fs::read(&dest).unwrap()).unwrap();
        assert_eq!(object, serde_json::json!({"a":1,"b":9}));
        assert_eq!(
            app_receipts(&f).entries[0].install_strategy,
            shine_core::install::AppInstallStrategy::JsonMerge {
                managed_keys: vec![],
                personal_keys: std::collections::BTreeSet::from(["b".into()])
            }
        );
    }
}

#[test]
fn json_merge_diff_uses_only_owned_keys_without_saved_exceptions() {
    let f = Fixture::new();
    let dest = install_demo_with_key_a(&f);
    fs::write(&dest, b"{\n  \"a\": 1,\n  \"mine\": true\n}\n").unwrap();
    fs::write(
        f.0.join("state/presets/app/demo/data"),
        br#"{"a":2,"extra":true}"#,
    )
    .unwrap();
    let out = f.run_expect_code(&["update", "app/demo", "--diff"], 0);
    let diff = String::from_utf8(out.stdout).unwrap();
    assert!(
        diff.contains("+  \"a\": 2") && !diff.contains("extra") && !diff.contains("-  \"mine\""),
        "{diff}"
    );
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(dest).unwrap()).unwrap(),
        serde_json::json!({"a":2,"mine":true})
    );
}

#[test]
fn app_move_preview_matches_occupied_and_modified_upgrade_decisions() {
    let f = Fixture::new();
    let old = install_demo_with_key_a(&f);
    let meta = f.0.join("state/presets/app/demo/shine.toml");
    fs::write(
        &meta,
        fs::read_to_string(&meta)
            .unwrap()
            .replace("~/demo", "~/next"),
    )
    .unwrap();
    let new = f.0.join("home/next/data");
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    fs::write(&new, b"occupied").unwrap();
    let preview = |reason: &str| {
        let out = f.run_expect_code(&["update", "app/demo", "--diff"], 0);
        let diff = String::from_utf8(out.stdout).unwrap();
        assert!(diff.contains(reason) && !diff.contains("+++ "), "{diff}");
    };
    preview("destination occupied");
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 1);
    assert_eq!(fs::read(&new).unwrap(), b"occupied");
    fs::remove_file(&new).unwrap();
    fs::write(&old, br#"{"a":99}"#).unwrap();
    preview("user modified");
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(old).unwrap(), br#"{"a":99}"#);
    assert!(!new.exists());
}

#[test]
fn app_json_relocation_only_writes_the_side_with_owned_keys() {
    let f = Fixture::new();
    let old = install_demo_with_key_a(&f);
    let original = br#"{"a":1,"b":9}"#;
    fs::write(&old, original).unwrap();
    configure_app_json_keys(&f, &["a", "b"]);
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(&old).unwrap(), original);
    let meta = f.0.join("state/presets/app/demo/shine.toml");
    configure_app_json_keys(&f, &["b"]);
    fs::write(
        &meta,
        fs::read_to_string(&meta)
            .unwrap()
            .replace("~/demo", "~/second")
            + "transforms=['template']\n",
    )
    .unwrap();
    fs::write(
        meta.with_file_name("data"),
        br#"{"b":"@@UNCONFIGURED_SETTING@@"}"#,
    )
    .unwrap();
    f.run_expect_code(&["app", "info", "demo"], 0);
    let preview = f.run_expect_code(&["update", "app/demo", "--diff"], 0);
    let diff = String::from_utf8(preview.stdout).unwrap();
    assert!(
        diff.contains(r#"-{"a":1,"b":9}"#) && diff.contains("+  \"b\": 9"),
        "{diff}"
    );
    assert!(
        diff.contains("No file written at") && diff.contains("second"),
        "{diff}"
    );
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&old).unwrap()).unwrap(),
        serde_json::json!({"b":9})
    );
    let personal = f.0.join("home/second/data");
    assert!(!personal.exists());
    fs::create_dir_all(personal.parent().unwrap()).unwrap();
    fs::write(&personal, b"personal bytes").unwrap();
    configure_app_json_keys(&f, &["a", "b"]);
    fs::write(
        &meta,
        fs::read_to_string(&meta)
            .unwrap()
            .replace("~/demo", "~/third"),
    )
    .unwrap();
    let preview = f.run_expect_code(&["update", "app/demo", "--diff"], 0);
    let diff = String::from_utf8(preview.stdout).unwrap();
    assert!(
        diff.contains("Old file unchanged") && diff.contains("+  \"a\": 1"),
        "{diff}"
    );
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(personal).unwrap(), b"personal bytes");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &fs::read(f.0.join("home/third/data")).unwrap()
        )
        .unwrap(),
        serde_json::json!({"a":1})
    );
}

#[test]
fn app_json_only_personal_keys_uninstall_leaves_exact_file() {
    let f = Fixture::new();
    let dest = install_demo_with_key_a(&f);
    configure_app_json_keys(&f, &["b"]);
    fs::write(&dest, br#"{"a":1,"b":null}"#).unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(app_receipts(&f).schema_version, 3);
    let edited = b"{   \"b\": null }";
    fs::write(&dest, edited).unwrap();
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(dest).unwrap(), edited);
}

#[test]
fn app_json_expansion_installs_absent_keys() {
    let f = Fixture::new();
    let dest = install_demo_with_key_a(&f);
    configure_app_json_keys(&f, &["a", "b"]);
    fs::write(&dest, br#"{"a":1,"user":true}"#).unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    let read = || serde_json::from_slice::<serde_json::Value>(&fs::read(&dest).unwrap()).unwrap();
    assert_eq!(read(), serde_json::json!({"a":1,"b":2,"user":true}));
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(read(), serde_json::json!({"user":true}));
}

#[test]
fn app_json_fallback_adopts_matching_keys_on_first_install() {
    let f = Fixture::new();
    configure_app_json_keys(&f, &["a"]);
    let preset = f.0.join("state/presets/app/demo");
    let meta = preset.join("shine.toml");
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(meta, format!("{base}generator={{script='unused.sh',when_env='UNCONFIGURED',env=[{{source='UNCONFIGURED',sensitivity='plain'}}]}}\n")).unwrap();
    fs::write(preset.join("unused.sh"), "# unused").unwrap();
    let dest = f.0.join("home/demo/data");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let existing = br#"{"a":1,"user":true}"#;
    fs::write(&dest, existing).unwrap();
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let receipt = fs::read_to_string(&manifest).unwrap();
    assert!(receipt.contains("app/demo/data"), "{receipt}");
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    assert_eq!(fs::read_to_string(manifest).unwrap(), receipt);
    assert_eq!(fs::read(&dest).unwrap(), existing);
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(dest).unwrap()).unwrap(),
        serde_json::json!({"user":true})
    );
}

#[test]
fn app_json_key_reordering_preserves_existing_receipt_and_converges() {
    let f = Fixture::new();
    configure_app_json_keys(&f, &["b", "a"]);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let receipt = fs::read(&manifest).unwrap();
    configure_app_json_keys(&f, &["a", "b"]);
    let output = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_stdout_contains(&output, "Nothing to upgrade");
    assert_eq!(fs::read(&manifest).unwrap(), receipt);
}

#[test]
fn app_strategy_switch_to_copy_preserves_unowned_json_even_with_replace_managed() {
    let f = Fixture::new();
    configure_app_strategy(&f, true);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let dest = f.0.join("home/demo/data");
    let manifest = f.0.join("state/app-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    let mixed = br#"{"key":1,"user":"keep"}"#;
    fs::write(&dest, mixed).unwrap();
    configure_app_strategy(&f, false);
    for args in [
        vec!["upgrade", "app/demo", "--yes"],
        vec!["install", "app/demo", "--replace-managed", "--yes"],
    ] {
        let output = f.run_expect_code(&args, 1);
        assert_stderr_contains(&output, "only selected JSON keys");
        assert_eq!(fs::read(&dest).unwrap(), mixed);
        assert_eq!(fs::read(&manifest).unwrap(), before);
    }
    fs::write(&dest, br#"{"key":1}"#).unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert!(!dest.exists());
}

#[test]
fn app_strategy_switch_to_json_preserves_copy_backup_until_uninstall() {
    let f = Fixture::new();
    configure_app_strategy(&f, false);
    let dest = f.0.join("home/demo/data");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"original").unwrap();
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    let installed = fs::read(&dest).unwrap();
    configure_app_strategy(&f, true);
    for args in [
        vec!["upgrade", "app/demo", "--yes"],
        vec!["install", "app/demo", "--yes", "--replace-managed"],
    ] {
        let output = f.run_expect_code(&args, 1);
        assert_stderr_contains(&output, "restore its original backup");
        assert_eq!(fs::read(&dest).unwrap(), installed);
        assert_eq!(fs::read(&manifest).unwrap(), before);
        assert_eq!(
            fs::read(dest.with_file_name("data.shine.bak")).unwrap(),
            b"original"
        );
    }
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(&dest).unwrap(), b"original");
}

#[test]
fn app_strategy_legacy_json_receipt_keeps_its_backup_on_removal() {
    let f = Fixture::new();
    configure_app_strategy(&f, true);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let manifest = f.0.join("state/app-manifest.toml");
    let dest = f.0.join("home/demo/data");
    let backup = dest.with_file_name("data.shine.bak");
    fs::write(&backup, b"original").unwrap();
    let mut legacy: shine_core::install::AppManifest =
        toml::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    legacy.entries[0].backup = Some(backup.clone());
    let legacy = toml::to_string(&legacy).unwrap();
    fs::write(&manifest, &legacy).unwrap();
    let before = fs::read(&dest).unwrap();
    let assert_preserved = |args: &[&str]| {
        let output = f.run_expect_code(args, 1);
        assert_stderr_contains(&output, "also claims a whole-file backup");
        assert_eq!(fs::read_to_string(&manifest).unwrap(), legacy);
        assert_eq!(fs::read(&dest).unwrap(), before);
        assert_eq!(fs::read(&backup).unwrap(), b"original");
    };
    assert_preserved(&["uninstall", "app/demo", "--yes", "--force"]);
    write_app_fixture(&f, "demo", "moved", &["data"]);
    assert_preserved(&["upgrade", "app/demo", "--yes"]);
    write_app_fixture(&f, "demo", "demo", &["other"]);
    assert_preserved(&["upgrade", "app/demo", "--prune-stale", "--yes"]);
}

#[test]
fn app_strategy_only_change_updates_receipt_on_upgrade_and_reinstall() {
    for command in ["upgrade", "install"] {
        let f = Fixture::new();
        configure_app_strategy(&f, false);
        f.run_expect_code(&["install", "app/demo", "--yes"], 0);
        configure_app_strategy(&f, true);
        let switched = f.run_expect_code(&[command, "app/demo", "--yes"], 0);
        assert!(
            !combined_output(&switched).contains("Restart demo"),
            "{switched:?}"
        );
        let manifest = f.0.join("state/app-manifest.toml");
        let receipt = fs::read_to_string(&manifest).unwrap();
        assert!(receipt.contains("json-merge"), "{command}: {receipt}");
        let retry = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
        assert_stdout_contains(&retry, "Nothing to upgrade");
        let dest = f.0.join("home/demo/data");
        fs::write(&dest, br#"{"key":1,"user":2}"#).unwrap();
        f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&dest).unwrap()).unwrap(),
            serde_json::json!({"user":2})
        );
    }
}

#[test]
fn install_relocation_preserves_the_original_receipt_and_restorable_backup() {
    let fixture = Fixture::new();
    let old = fixture.0.join("home/old/data");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, b"original").unwrap();
    write_app_fixture(&fixture, "demo", "old", &["data"]);
    fixture.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let manifest = fixture.0.join("state/app-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    write_app_fixture(&fixture, "demo", "new", &["data"]);
    for replace in [false, true] {
        let mut args = vec!["install", "app/demo", "--yes"];
        if replace {
            args.push("--replace-managed");
        }
        let output = fixture.run_expect_code(&args, 1);
        assert!(String::from_utf8_lossy(&output.stderr).contains("shine upgrade app/<category>"));
        assert_eq!(fs::read(&manifest).unwrap(), before);
        assert_eq!(fs::read(&old).unwrap(), b"managed");
        assert_eq!(
            fs::read(old.with_file_name("data.shine.bak")).unwrap(),
            b"original"
        );
        assert!(!fixture.0.join("home/new/data").exists());
    }
    fixture.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(&old).unwrap(), b"original");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn install_rejects_an_alias_of_another_receipts_destination() {
    let f = Fixture::new();
    write_app_fixture(&f, "a", "shared", &["Config"]);
    f.run_expect_code(&["install", "app/a", "--yes"], 0);
    let receipt = f.0.join("state/app-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    let meta = write_app_fixture(&f, "b", "shared", &["config"]);
    fs::write(meta.with_file_name("config"), b"second").unwrap();
    for replace in [false, true] {
        let mut args = vec!["install", "app/b", "--yes", "--verbose"];
        if replace {
            args.push("--replace-managed");
        }
        let output = f.run_expect_code(&args, 1);
        assert!(String::from_utf8_lossy(&output.stdout).contains("app_destination_occupied"));
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert_eq!(
            fs::read(f.0.join("home/shared/Config")).unwrap(),
            b"managed"
        );
        assert!(!f.0.join("home/shared/config.shine.bak").exists());
    }
}

#[test]
fn app_install_reserves_receipt_backups_and_planned_backups() {
    let f = Fixture::new();
    let dest = f.0.join("home/shared/config");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"original").unwrap();
    write_app_fixture(&f, "a", "shared", &["config", "config.shine.bak"]);
    f.run_expect_code(&["install", "app/a", "--yes"], 1);
    assert_eq!(fs::read(&dest).unwrap(), b"original");
    write_app_fixture(&f, "a", "shared", &["config"]);
    fs::remove_file(f.0.join("state/presets/app/a/config.shine.bak")).unwrap();
    f.run_expect_code(&["install", "app/a", "--yes"], 0);
    let receipt = f.0.join("state/app-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    write_app_fixture(&f, "b", "shared", &["config.shine.bak"]);
    for replace in [false, true] {
        let mut args = vec!["install", "app/b", "--yes"];
        if replace {
            args.push("--replace-managed");
        }
        f.run_expect_code(&args, 1);
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert_eq!(
            fs::read(dest.with_file_name("config.shine.bak")).unwrap(),
            b"original"
        );
    }
    f.run_expect_code(&["uninstall", "app/a", "--yes"], 0);
    assert_eq!(fs::read(dest).unwrap(), b"original");
}

#[test]
fn stale_prune_cannot_offer_a_destination_that_will_restore_a_backup() {
    let f = Fixture::new();
    let dest = f.0.join("home/shared/config");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"user original").unwrap();
    let meta = write_app_fixture(&f, "a", "shared", &["old"]);
    let metadata = |source| {
        format!(
            "metadata_schema_version=2\ndest='~/shared'\n[[files]]\nsource='{source}'\ntarget='config'\n"
        )
    };
    fs::write(&meta, metadata("old")).unwrap();
    f.run_expect_code(&["install", "app/a", "--yes"], 0);
    let receipt = f.0.join("state/app-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    fs::rename(meta.with_file_name("old"), meta.with_file_name("new")).unwrap();
    fs::write(meta, metadata("new")).unwrap();
    let result = f.run_expect_code(
        &["upgrade", "app/a", "--prune-stale", "--yes", "--verbose"],
        1,
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("app_destination_occupied"));
    assert_eq!(fs::read(&receipt).unwrap(), before);
    assert_eq!(fs::read(&dest).unwrap(), b"managed");
    assert_eq!(
        fs::read(dest.with_file_name("config.shine.bak")).unwrap(),
        b"user original"
    );
}

fn apps_sharing_destination_root() -> Fixture {
    let fixture = Fixture::new();
    write_app_fixture(&fixture, "a", "shared", &["data"]);
    write_app_fixture(&fixture, "b", "shared", &["keep"]);
    for target in ["app/a", "app/b"] {
        fixture.run_expect_code(&["install", target, "--yes"], 0);
    }
    fixture
}

#[test]
fn targeted_prune_keeps_destinations_owned_outside_its_scope_blocked() {
    let fixture = apps_sharing_destination_root();
    write_app_fixture(&fixture, "a", "new-a", &["data"]);
    write_app_fixture(&fixture, "b", "shared", &["keep", "data"]);
    let receipt = fixture.0.join("state/app-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    let output = fixture.run_expect_code(
        &["upgrade", "app/b", "--prune-stale", "--yes", "--verbose"],
        1,
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("app_destination_occupied"));
    assert_eq!(fs::read(receipt).unwrap(), before);
    assert_eq!(
        fs::read(fixture.0.join("home/shared/data")).unwrap(),
        b"managed"
    );
}

#[test]
fn skip_admin_defers_unsupported_json_transfer_without_approving_it() {
    let f = apps_sharing_destination_root();
    let notes = stage_app_upgrade(&f, "notes");
    fs::rename(f.0.join("state/presets/app/a"), f.0.join("retired")).unwrap();
    let b = write_app_fixture(&f, "b", "shared", &["keep", "data"]);
    let plain = fs::read_to_string(&b).unwrap();
    fs::write(
        &b,
        format!("{plain}install_mode='json-merge'\nmanaged_keys=['mine']\n{ADMIN_FILE}"),
    )
    .unwrap();
    fs::write(b.with_file_name("data"), br#"{"mine":1}"#).unwrap();
    let original = app_receipts(&f);
    let denied = f.run_expect_code(&["upgrade", "--prune-stale", "--yes"], 1);
    assert!(String::from_utf8_lossy(&denied.stderr).contains("cannot take over a retiring path"));
    assert_eq!(app_receipts(&f), original);
    let args = ["upgrade", "--prune-stale", "--skip-admin", "--yes"];
    let rollback = notes.with_file_name("content.shine.rollback");
    fs::write(&rollback, b"local").unwrap();
    let before = upgrade_tree_state(&f.0);
    f.run_expect_code(&args, 1);
    assert_eq!(upgrade_tree_state(&f.0), before);
    fs::remove_file(rollback).unwrap();
    // Exercise both formal review and the converged preview.
    let mut first = None;
    for _ in 0..2 {
        let out = f.run_expect_code(&args, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        for notice in [
            "Skip app/a ",
            "Skip app/b ",
            "cannot take over a retiring path",
        ] {
            assert_occurrences(&text, notice, 1);
        }
        assert_eq!(fs::read(&notes).unwrap(), b"updated");
        assert_eq!(fs::read(f.0.join("home/shared/data")).unwrap(), b"managed");
        let current = app_receipts(&f);
        assert_app_receipt_kept(&original, &current, "app/a/data");
        if let Some(previous) = first.replace(current.clone()) {
            assert_eq!(current, previous);
        }
    }
}

#[test]
fn skip_admin_defers_both_sides_of_a_privileged_destination_transfer() {
    let f = apps_sharing_destination_root();
    let protected = stage_protected_app_upgrade(&f);
    let notes = stage_app_upgrade(&f, "notes");
    fs::rename(f.0.join("state/presets/app/a"), f.0.join("retired")).unwrap();
    let b = write_app_fixture(&f, "b", "shared", &["keep", "data"]);
    fs::write(b.with_file_name("data"), b"new owner").unwrap();
    let plain = fs::read_to_string(&b).unwrap();
    fs::write(&b, format!("{plain}{ADMIN_FILE}")).unwrap();

    let path = f.0.join("home/shared/data");
    let original = app_receipts(&f);
    let args = ["upgrade", "--prune-stale", "--skip-admin", "--yes"];
    fs::write(&path, b"user edit").unwrap();
    let before = upgrade_tree_state(&f.0);
    let denied = f.run_expect_code(&args, 1);
    let err = String::from_utf8_lossy(&denied.stderr);
    for detail in ["app/b", "data", "app_destination_occupied"] {
        assert!(err.contains(detail), "{err}");
    }
    assert_eq!(upgrade_tree_state(&f.0), before);

    fs::write(&path, b"managed").unwrap();
    let out = f.run_expect_code(&args, 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("cannot take over a retiring path"));
    let reason = "administrator required for this category or a linked transfer";
    for category in ["a", "b"] {
        assert_occurrences(&text, &format!("Skip app/{category} ({reason})"), 1);
    }
    let deferred = app_receipts(&f);
    assert_eq!(fs::read(notes).unwrap(), b"updated");
    assert_eq!(fs::read(&path).unwrap(), b"managed");
    assert_app_receipt_kept(&original, &deferred, "app/a/data");
    assert!(deferred.find_by_source("app/b/data").is_none());

    fs::write(b, plain).unwrap();
    f.run_expect_code(&args, 0);
    let after = app_receipts(&f);
    assert_eq!(fs::read(&path).unwrap(), b"new owner");
    let owner = after.find_by_source("app/b/data").unwrap();
    assert!(owner.destination.ends_with("shared/data"));
    assert!(after.find_by_source("app/a/data").is_none());
    assert_eq!(fs::read(protected).unwrap(), b"managed");
}

#[test]
fn bare_upgrade_reports_legacy_metadata_for_the_platform_selected_category() {
    let f = Fixture::with_cached_version();
    let base = f.0.join("state/presets");
    let shell = base.join("shell/demo");
    fs::create_dir_all(&shell).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    fs::write(shell.join(script), "# Never executed\n").unwrap();
    f.run_expect_code(&["trust", "grant", "shell/demo/tool", "--yes"], 0);
    f.run_expect_code(&["shell", "install", "demo", "--yes"], 0);
    let other = if cfg!(windows) { "macos" } else { "windows" };
    let app = write_app_fixture(&f, "demo", "demo", &["data"]);
    fs::write(
        app,
        format!("metadata_schema_version=2\ndest={{{other}='~/demo'}}\n"),
    )
    .unwrap();
    let before = upgrade_tree_state(&f.0);
    for target in ["shell/demo", "demo"] {
        let out = f.run_expect_code(&["upgrade", target], 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert_occurrences(&text, "legacy_metadata", 1);
        assert!(
            text.contains("shell/demo") && text.contains("Nothing to upgrade."),
            "{text}"
        );
        assert_eq!(upgrade_tree_state(&f.0), before);
    }
}

#[test]
fn bare_upgrade_checks_the_resolved_app_despite_a_same_named_sys_directory() {
    let fixture = Fixture::new();
    let meta = write_app_fixture(&fixture, "macos", "demo", &["data"]);
    fixture.run_expect_code(&["install", "app/macos", "--yes"], 0);
    fs::write(&meta, "dest='~/demo'\n[[files]]\nsource='data'\n").unwrap();
    fs::write(meta.with_file_name("data"), b"new").unwrap();
    let sys = fixture.0.join("state/presets/sys/macos");
    fs::create_dir_all(&sys).unwrap();
    fs::write(sys.join("shine.toml"), "version=2\n").unwrap();
    for target in ["macos", "app/macos"] {
        let output = fixture.run_expect_code(&["upgrade", target, "--yes"], 1);
        assert!(String::from_utf8_lossy(&output.stdout).contains("app/macos/shine.toml"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("Preset compatibility"));
        assert_eq!(
            fs::read(fixture.0.join("home/demo/data")).unwrap(),
            b"managed"
        );
    }
}

#[test]
fn app_inspection_reports_foreign_ownership_without_showing_the_other_receipt() {
    let f = Fixture::new();
    write_app_fixture(&f, "a", "shared", &["data"]);
    f.run_expect_code(&["install", "app/a", "--yes"], 0);
    write_app_fixture(&f, "a", "new-a", &["data"]);
    write_app_fixture(&f, "b", "shared", &["data"]);
    fs::write(f.0.join("home/shared/data"), b"foreign-content-marker").unwrap();
    for args in [vec!["app", "info", "b", "--diff"], vec!["info", "app/b"]] {
        let stdout = String::from_utf8(f.run_expect_code(&args, 0).stdout).unwrap();
        assert!(stdout.contains("destination occupied"), "{stdout}");
        assert!(
            !stdout.contains("Manifest hash") && !stdout.contains("foreign-content-marker"),
            "{stdout}"
        );
    }
    for args in [
        &["info", "app/b", "--verbose", "--diff"][..],
        &["update", "app/b"],
    ] {
        let out = f.run_expect_code(args, 1);
        assert_stderr_contains(&out, "installed item not found");
    }

    // A new file in an installed category still needs a visible ownership conflict.
    write_app_fixture(&f, "b", "shared", &["keep"]);
    f.run_expect_code(&["install", "app/b", "--yes"], 0);
    write_app_fixture(&f, "b", "shared", &["keep", "data", "new"]);
    for args in [
        &["info", "app/b/data", "--verbose", "--diff"][..],
        &["update", "app/b"],
        &["update", "--diff"],
        &["update", "--verbose", "--diff", "--run-generators"],
    ] {
        let stdout = String::from_utf8(f.run_expect_code(args, 0).stdout).unwrap();
        assert!(stdout.contains("destination occupied"), "{args:?} {stdout}");
        assert!(!stdout.contains("foreign-content-marker"), "{stdout}");
        if args[0] == "update" {
            assert!(
                stdout.contains("b/new") && !stdout.contains("shine upgrade app/b"),
                "{stdout}"
            );
        } else {
            assert!(!stdout.contains("Manifest hash"), "{stdout}");
        }
    }
}

#[test]
fn qualified_app_inspection_skips_unrelated_invalid_metadata() {
    let f = Fixture::new();
    let valid = write_app_fixture(&f, "demo", "demo", &["data"]);
    f.run_expect_code(&["install", "app/demo", "--yes"], 0);
    let broken = write_app_fixture(&f, "broken", "broken", &["other"]);
    f.run_expect_code(&["install", "app/broken", "--yes"], 0);
    fs::write(broken, "files=7").unwrap();
    for args in [
        vec!["app", "info", "demo"],
        vec!["info", "app/demo/data"],
        vec!["update", "app/demo"],
    ] {
        f.run_expect_code(&args, 0);
    }
    f.run_expect_code(&["app", "info", "broken"], 1);
    let global = f.run_expect_code(&["list", "--available"], 1);
    assert!(String::from_utf8_lossy(&global.stderr).contains("app/broken/shine.toml"));
    fs::write(valid.with_file_name("data"), "update").unwrap();
    f.run_expect_code(&["upgrade", "--yes"], 1);
    let dest = f.0.join("home/demo/data");
    assert_eq!(fs::read(&dest).unwrap(), b"managed");
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(dest).unwrap(), b"update");
    assert_eq!(fs::read(f.0.join("home/broken/other")).unwrap(), b"managed");
    fs::write(valid, "files=7").unwrap();
    f.run_expect_code(&["info", "app/demo"], 1);
}

#[test]
fn targeted_uninstall_skips_unrelated_broken_metadata() {
    let f = Fixture::new();
    write_app_fixture(&f, "demo", "demo", &["data"]);
    let other = write_app_fixture(&f, "other", "other", &["keep"]);
    for target in ["app/demo", "app/other"] {
        f.run_expect_code(&["install", target, "--yes"], 0);
    }
    fs::write(other, "files=7").unwrap();
    f.run_expect_code(&["uninstall", "app/demo", "--yes"], 0);
    assert!(!f.0.join("home/demo/data").exists());
    assert_eq!(fs::read(f.0.join("home/other/keep")).unwrap(), b"managed");
    let manifest = fs::read_to_string(f.0.join("state/app-manifest.toml")).unwrap();
    assert!(manifest.contains("app/other/keep"));
    assert!(!manifest.contains("app/demo/data"));
}

#[test]
fn targeted_upgrade_keeps_category_scope_consent_and_summary_contracts() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let presets = state.join("presets");
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    for category in ["demo", "other"] {
        let preset = presets.join("app").join(category);
        fs::create_dir_all(&preset).unwrap();
        let dest = toml::Value::String(destination.join(category).to_string_lossy().into_owned())
            .to_string();
        fs::write(preset.join("shine.toml"), format!("metadata_schema_version = 2\ndest = {dest}\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'one.txt'\n[[files]]\nsource = 'two.txt'\n")).unwrap();
        for file in ["one.txt", "two.txt"] {
            fs::write(preset.join(file), "v1").unwrap();
        }
    }
    let run = |args: &[&str]| fixture.run_with_presets(&presets, args);
    for category in ["demo", "other"] {
        let installed = run(&["app", "install", category, "--yes"]);
        assert!(installed.status.success(), "{installed:?}");
        for file in ["one.txt", "two.txt"] {
            fs::write(presets.join("app").join(category).join(file), "v2").unwrap();
        }
    }
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
    let rejected = run(&["upgrade", "app/demo/one.txt"]);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert_stderr_contains(&rejected, "approval requires");
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    assert_eq!(fs::read(destination.join("demo/one.txt")).unwrap(), b"v1");

    // A file suffix intentionally still selects the entire category, not one file.
    let upgraded = run(&["upgrade", "app/demo/one.txt", "--yes"]);
    assert!(upgraded.status.success(), "{upgraded:?}");
    assert_stdout_contains(&upgraded, "1 preset updated");
    for file in ["one.txt", "two.txt"] {
        assert_eq!(
            fs::read(destination.join("demo").join(file)).unwrap(),
            b"v2"
        );
        assert_eq!(
            fs::read(destination.join("other").join(file)).unwrap(),
            b"v1"
        );
    }
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
    let noop = run(&["upgrade", "app/demo", "--yes"]);
    assert!(noop.status.success(), "{noop:?}");
    assert_stdout_contains(&noop, "Nothing to upgrade.");
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);

    fs::write(destination.join("demo/one.txt"), "user edit").unwrap();
    fs::write(presets.join("app/demo/one.txt"), "v3").unwrap();
    let preserved = run(&["upgrade", "app/demo", "--yes"]);
    assert!(preserved.status.success(), "{preserved:?}");
    assert_stdout_contains(&preserved, "1 user-modified (kept)");
    assert_eq!(
        fs::read(destination.join("demo/one.txt")).unwrap(),
        b"user edit"
    );
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);

    // Stale-receipt pruning remains actionable independently of content updates.
    fs::write(destination.join("demo/one.txt"), "v2").unwrap();
    fs::write(presets.join("app/demo/one.txt"), "v2").unwrap();
    let metadata_path = presets.join("app/demo/shine.toml");
    let metadata = fs::read_to_string(&metadata_path).unwrap();
    fs::write(
        &metadata_path,
        metadata.replace("[[files]]\nsource = 'two.txt'\n", ""),
    )
    .unwrap();
    let denied = run(&["upgrade", "app/demo", "--prune-stale"]);
    assert_eq!(denied.status.code(), Some(1), "{denied:?}");
    assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("Nothing to upgrade."));
    assert_eq!(fs::read(destination.join("demo/two.txt")).unwrap(), b"v2");
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    let pruned = run(&["upgrade", "app/demo", "--prune-stale", "--yes"]);
    assert!(pruned.status.success(), "{pruned:?}");
    assert!(!destination.join("demo/two.txt").exists());
    assert_eq!(fs::read(destination.join("demo/one.txt")).unwrap(), b"v2");
    assert_eq!(fs::read(destination.join("other/two.txt")).unwrap(), b"v1");
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
    let manifest: shine_core::install::AppManifest =
        toml::from_str(std::str::from_utf8(&receipt).unwrap()).unwrap();
    let sources = manifest
        .entries
        .iter()
        .map(|entry| entry.source.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(!sources.contains("app/demo/two.txt"));
    assert!(sources.contains("app/demo/one.txt"));
    assert!(sources.contains("app/other/two.txt"));
    let before = upgrade_tree_state(&fixture.0);
    let noop = run(&["upgrade", "app/demo", "--prune-stale"]);
    assert!(noop.status.success(), "{noop:?}");
    assert!(String::from_utf8_lossy(&noop.stdout).contains("Nothing to upgrade."));
    assert_eq!(upgrade_tree_state(&fixture.0), before);

    let reject = |args: &[&str], error: &str| {
        let invalid = run(args);
        assert!(!invalid.status.success(), "{invalid:?}");
        assert_stderr_contains(&invalid, error);
        assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    };
    // An unusable trust store must not hide an invalid Sys selector or option.
    for broken in [false, true] {
        if broken {
            fs::create_dir(state.join("trust.toml")).unwrap();
        }
        for target in ["sys/", "sys/demo/extra", "sys/bad.id"] {
            reject(&["upgrade", target, "--yes"], "invalid system target");
        }
        reject(
            &["upgrade", "sys/demo", "--prune-stale", "--yes"],
            "applies only to app targets",
        );
    }
}

#[test]
#[cfg(unix)]
fn targeted_upgrade_distinguishes_nonfatal_hook_and_generator_failures() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let presets = state.join("presets");
    let preset = presets.join("app/demo");
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&preset).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version = 3\n[env]\nENABLE = '1'\n",
    )
    .unwrap();
    let dest = toml::Value::String(destination.to_string_lossy().into_owned()).to_string();
    let metadata = format!(
        "metadata_schema_version = 2\ndest = {dest}\npost_install = {{ command = '/bin/sh', args = ['-c', 'exit 6'] }}\npost_upgrade = {{ command = '/bin/sh', args = ['-c', 'exit 7'] }}\n[permissions]\nschema_version = 1\ncommands = ['/bin/sh']\nfilesystem = [{{ access = ['execute'], base = 'preset', path = 'generate.sh' }}]\nenvironment = [{{ name = 'ENABLE', sensitivity = 'plain' }}]\n[[files]]\nsource = 'config.txt'\nrestart_hint = 'Restart demo'\ngenerator = {{ script = 'generate.sh', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], when_env = 'ENABLE' }}\n"
    );
    fs::write(preset.join("shine.toml"), metadata).unwrap();
    fs::write(preset.join("config.txt"), "fallback").unwrap();
    let script = preset.join("generate.sh");
    let write_script = |body: &str| {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&script, body).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let run = |args: &[&str]| fixture.run_with_presets(&presets, args);
    write_script("#!/bin/sh\nprintf v1\n");
    let trusted = run(&["trust", "grant", "app/demo", "--yes"]);
    assert!(trusted.status.success(), "{trusted:?}");
    let installed = run(&["install", "app/demo", "--yes"]);
    assert!(installed.status.success(), "{installed:?}");
    assert_stderr_contains(&installed, "/bin/sh exited with 6");
    assert_stdout_contains(&installed, "1 installed");
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"v1");
    let initial_receipt = fs::read(state.join("app-manifest.toml")).unwrap();

    write_script("#!/bin/sh\nprintf v2\n");
    // Snapshot trust must be renewed for changed executable input.
    let untrusted = run(&["upgrade", "app/demo", "--yes"]);
    assert!(!untrusted.status.success(), "{untrusted:?}");
    assert_stderr_contains(&untrusted, "Plan is blocked");
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"v1");
    assert_eq!(
        fs::read(state.join("app-manifest.toml")).unwrap(),
        initial_receipt
    );
    let trusted = run(&["trust", "grant", "app/demo", "--yes"]);
    assert!(trusted.status.success(), "{trusted:?}");
    let upgraded = run(&["upgrade", "app/demo", "--yes"]);
    assert!(upgraded.status.success(), "{upgraded:?}");
    let stdout = String::from_utf8_lossy(&upgraded.stdout);
    assert!(stdout.contains("1 preset updated"), "{upgraded:?}");
    assert!(stdout.contains("Restart demo"), "{upgraded:?}");
    assert_stderr_contains(&upgraded, "/bin/sh exited with 7");
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"v2");
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();

    write_script("#!/bin/sh\nexit 9\n");
    let trusted = run(&["trust", "grant", "app/demo", "--yes"]);
    assert!(trusted.status.success(), "{trusted:?}");
    let failed = run(&["upgrade", "app/demo", "--yes"]);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let text = String::from_utf8_lossy(&failed.stdout);
    assert!(
        text.contains("Upgrade incomplete") && text.contains("1 failed"),
        "{text}"
    );
    assert!(!text.contains("nothing changed"), "{text}");
    assert_stderr_contains(&failed, "1 managed configuration item(s) failed");
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"v2");
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    // Install preserves the last good file on generator failure; unlike upgrade,
    // that existing policy is a warning, not a failed file result.
    let preserved = run(&["app", "install", "demo", "--yes"]);
    assert!(preserved.status.success(), "{preserved:?}");
    let stdout = String::from_utf8_lossy(&preserved.stdout);
    assert!(
        stdout.contains("1 skipped") && !stdout.contains("Install incomplete"),
        "{stdout}"
    );
    assert_stderr_contains(&preserved, "generator unavailable; installed copy kept");
    assert_eq!(fs::read(destination.join("config.txt")).unwrap(), b"v2");
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
}

#[test]
fn top_level_uninstall_uses_receipts_after_app_source_removal() {
    for target in ["app/retired", "retired"] {
        let fixture = Fixture::with_cached_version();
        let state = fixture.0.join("state");
        let preset = state.join("presets/app/retired");
        let destination = fixture.0.join("destination");
        fs::create_dir_all(&preset).unwrap();
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("config.txt"), "original").unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let dest = toml::Value::String(destination.to_string_lossy().into_owned()).to_string();
        fs::write(preset.join("shine.toml"), format!("metadata_schema_version = 2\ndest = {dest}\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.txt'\n")).unwrap();
        fs::write(preset.join("config.txt"), "managed").unwrap();
        let run = |args: &[&str]| {
            fixture
                .command()
                .env("SHINE_PRESETS", state.join("presets"))
                .args(args)
                .output()
                .unwrap()
        };
        let installed = run(&["install", "app/retired", "--yes"]);
        assert!(installed.status.success(), "{installed:?}");
        fs::remove_dir_all(&preset).unwrap();
        let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
        let preview = run(&["uninstall", target, "--dry-run"]);
        assert!(preview.status.success(), "{preview:?}");
        assert_eq!(
            fs::read(destination.join("config.txt")).unwrap(),
            b"managed"
        );
        assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
        let unapproved = run(&["uninstall", target]);
        assert!(!unapproved.status.success(), "{unapproved:?}");
        assert!(String::from_utf8_lossy(&unapproved.stderr).contains("approval requires"));
        fs::write(destination.join("config.txt"), "user edit").unwrap();
        let protected = run(&["uninstall", target, "--yes"]);
        assert!(!protected.status.success(), "{protected:?}");
        assert_eq!(
            fs::read(destination.join("config.txt")).unwrap(),
            b"user edit"
        );
        assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
        // A same-name Shell source makes the shorthand ambiguous even though
        // the App source is gone. Explicit App selection must still work.
        let shell = state.join("presets/shell/retired");
        fs::create_dir_all(&shell).unwrap();
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        fs::write(shell.join("shine.toml"), format!("[[files]]\nsource = '{script}'\ntarget = 'tool'\n[files.permissions]\nschema_version = 1\n")).unwrap();
        fs::write(shell.join(script), "# fixture; never executed\n").unwrap();
        let ambiguous = run(&["uninstall", "retired", "--yes", "--force"]);
        assert!(!ambiguous.status.success(), "{ambiguous:?}");
        assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("ambiguous"));
        assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
        if target == "retired" {
            fs::remove_dir_all(&shell).unwrap();
        }
        let removed = run(&["uninstall", target, "--yes", "--force"]);
        assert!(removed.status.success(), "{removed:?}");
        assert_eq!(
            fs::read(destination.join("config.txt")).unwrap(),
            b"original"
        );
        assert!(!state.join("app-manifest.toml").exists());
    }
}

#[cfg(unix)]
#[test]
fn f17_proxy_terminal_rebind_distinguishes_newline_from_literal_escape() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    let receipt = state.join("proxy-manifest.toml");
    fs::write(
        state.join("config.toml"),
        "[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\nenabled=false\n",
    )
    .unwrap();
    let paths = ["a\nb", r"a\nb"].map(|name| {
        let dir = f.0.join(name);
        fs::create_dir(&dir).unwrap();
        let target = dir.join("demo");
        fs::write(&target, b"fixture, never executed").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        target
    });
    let review = |index: usize, accept: bool| {
        let mut cmd = f.command();
        cmd.env("PATH", paths[index].parent().unwrap())
            .env_remove("SUDO_USER")
            .args(["env", "proxy", "install", "demo", "--with", "TOKEN"]);
        let mut shown = None;
        let (status, text, _) = run_terminal_review(cmd, false, |output| {
            if shown.is_none() && output.contains("Rebind this proxy?") {
                shown = Some(
                    output
                        .lines()
                        .find(|s| s.starts_with("Proxy demo -> "))
                        .unwrap()
                        .to_owned(),
                );
                return Some(if accept { b"y" } else { b"n" });
            }
            None
        });
        assert_eq!(status.success(), accept, "{text:?}");
        if accept {
            let manifest: toml::Table =
                toml::from_str(&fs::read_to_string(&receipt).unwrap()).unwrap();
            assert_eq!(
                manifest["entries"]["demo"]["target"].as_str(),
                paths[index].to_str()
            );
        } else {
            assert!(text.contains("rebind cancelled"), "{text:?}");
        }
        shown.unwrap()
    };
    let newline = review(0, true);
    let read = || {
        ["config.toml", "proxy-manifest.toml", "bin/demo"]
            .map(|file| fs::read(state.join(file)).unwrap())
    };
    let before = read();
    let literal = review(1, false);
    assert_eq!(read(), before);
    assert_eq!(review(1, true), literal);
    assert_ne!(newline, literal);
    assert!(newline.contains(r"/a\nb/demo") && literal.contains(r"/a\\nb/demo"));
    assert!(!newline.chars().chain(literal.chars()).any(char::is_control));
}

#[cfg(windows)]
#[test]
fn proxy_executable_suffixes_reject_before_target_lookup_or_state_writes() {
    let fixture = Fixture::new();
    for name in [
        "missing.exe",
        "missing.EXE",
        "missing.com",
        "missing.bat",
        "missing.cmd",
        "missing.ps1",
    ] {
        let output = fixture.run(&["env", "proxy", "install", name, "--with", "TOKEN"]);
        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("must omit executable extensions"),
            "{output:?}"
        );
        assert!(stderr.contains("use `missing`"), "{output:?}");
        assert!(!fixture.0.join("state").exists());
    }
}

#[cfg(unix)]
#[test]
fn app_install_reports_file_failures_without_hiding_partial_success() {
    use std::os::unix::fs::PermissionsExt;

    for partial in [false, true] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let preset = state.join("presets/app/demo");
        let destination = fixture.0.join("destination");
        fs::create_dir_all(&preset).unwrap();
        fs::write(
            state.join("config.toml"),
            "schema_version = 3\n[env]\nENABLE = '1'\n",
        )
        .unwrap();
        let dest = toml::Value::String(destination.to_string_lossy().into_owned()).to_string();
        let extra = if partial {
            "[[files]]\nsource = 'good.txt'\n"
        } else {
            ""
        };
        fs::write(preset.join("shine.toml"), format!(
            "metadata_schema_version = 2\ndest = {dest}\n[permissions]\nschema_version = 1\nfilesystem = [{{ access = ['execute'], base = 'preset', path = 'generate.sh' }}]\nenvironment = [{{ name = 'ENABLE', sensitivity = 'plain' }}]\n[[files]]\nsource = 'config.json'\ninstall_mode = 'json-merge'\nmanaged_keys = ['demo']\ngenerator = {{ script = 'generate.sh', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], when_env = 'ENABLE' }}\n{extra}"
        )).unwrap();
        fs::write(preset.join("config.json"), r#"{"demo":1}"#).unwrap();
        fs::write(preset.join("good.txt"), "good").unwrap();
        let script = preset.join("generate.sh");
        fs::write(&script, "#!/bin/sh\nprintf invalid-json\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let trusted = fixture.run(&["trust", "grant", "app/demo", "--yes"]);
        assert!(trusted.status.success(), "{trusted:?}");
        // Exercise both public spellings through normal approval and execution.
        let args = if partial {
            vec!["install", "app/demo", "--yes"]
        } else {
            vec!["app", "install", "demo", "--yes"]
        };
        let output = fixture.run_no_color(&args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            stdout.contains("Install incomplete") && stdout.contains("1 failed"),
            "{stdout}"
        );
        assert!(
            !stdout.contains("Done") && !stdout.contains("nothing changed"),
            "{stdout}"
        );
        assert!(stderr.contains("demo/config.json: json-merge"), "{stderr}");
        assert!(
            !stderr.contains("Error:") && !stderr.contains("command incomplete;"),
            "{stderr}"
        );
        assert!(!destination.join("config.json").exists());
        let receipt = fs::read_to_string(state.join("app-manifest.toml")).unwrap();
        assert!(!receipt.contains("config.json"), "{receipt}");
        if partial {
            assert!(stdout.contains("1 installed"), "{stdout}");
            assert_eq!(fs::read(destination.join("good.txt")).unwrap(), b"good");
            assert!(receipt.contains("good.txt"), "{receipt}");
        }
    }
}

#[test]
fn app_preflight_rejects_file_directory_overlap_in_both_orders() {
    for child in [
        "prefs/child",
        "prefs.shine.rollback/child",
        "prefs.shine.bak/child",
    ] {
        for targets in [["prefs", child], [child, "prefs"]] {
            let f = Fixture::new();
            let meta = write_app_fixture(&f, "demo", "settings", &["one", "two"]);
            let dest = f.0.join("home/settings");
            fs::create_dir(&dest).unwrap();
            if child.contains(".bak") {
                fs::write(dest.join("prefs"), "original").unwrap();
            }
            let mut body = fs::read_to_string(&meta).unwrap();
            for (source, target) in ["one", "two"].into_iter().zip(targets) {
                body = body.replace(
                    &format!("source='{source}'"),
                    &format!("source='{source}'\ntarget='{target}'"),
                );
            }
            fs::write(&meta, body).unwrap();
            let before = upgrade_tree_state(&dest);
            for flag in ["--dry-run", "--yes"] {
                let out = f.run_expect_code(&["app", "install", "demo", flag], 1);
                assert_stderr_contains(&out, "required as a directory");
                assert_eq!(upgrade_tree_state(&dest), before);
                assert!(!f.0.join("state/app-manifest.toml").exists());
                assert!(!f.0.join("state/app-operation-journal.toml").exists());
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn separate_app_installs_cannot_share_a_rollback_directory_through_an_alias() {
    for (first, second) in [
        ("link/prefs", "real/prefs.shine.rollback/child"),
        ("link/prefs.shine.rollback/child", "real/prefs"),
    ] {
        let f = Fixture::new();
        let dest = f.0.join("home/settings");
        fs::create_dir_all(dest.join("real")).unwrap();
        std::os::unix::fs::symlink(dest.join("real"), dest.join("link")).unwrap();
        for (category, target) in [("first", first), ("second", second)] {
            let meta = write_app_fixture(&f, category, "settings", &["data"]);
            let mut body = fs::read_to_string(&meta).unwrap();
            body.push_str(&format!("target='{target}'\n"));
            fs::write(meta, body).unwrap();
        }
        f.run_expect_code(&["app", "install", "first", "--yes"], 0);
        let before = upgrade_tree_state(&dest);
        let manifest = f.0.join("state/app-manifest.toml");
        let receipt = fs::read(&manifest).unwrap();
        for flag in ["--dry-run", "--yes"] {
            let out = f.run_expect_code(&["app", "install", "second", flag], 1);
            assert!(String::from_utf8_lossy(&out.stderr).contains("required as a directory"));
            assert_eq!(upgrade_tree_state(&dest), before);
            assert_eq!(fs::read(&manifest).unwrap(), receipt);
        }
        f.run_expect_code(&["app", "uninstall", "first", "--yes"], 0);
    }
}

#[test]
fn app_upgrade_checks_new_directories_before_updating_existing_files() {
    let f = Fixture::new();
    let meta = write_app_fixture(&f, "demo", "settings", &["prefs"]);
    f.run_expect_code(&["app", "install", "demo", "--yes"], 0);
    let dest = f.0.join("home/settings");
    let manifest = f.0.join("state/app-manifest.toml");
    let receipt = fs::read(&manifest).unwrap();
    let before = upgrade_tree_state(&dest);
    fs::write(meta.with_file_name("prefs"), "changed").unwrap();
    fs::write(meta.with_file_name("extra"), "extra").unwrap();
    let mut body = fs::read_to_string(&meta).unwrap();
    body.push_str("[[files]]\nsource='extra'\ntarget='prefs.shine.rollback/child'\n");
    fs::write(&meta, &body).unwrap();
    let out = f.run_expect_code(&["upgrade", "app/demo", "--yes"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("required as a directory"));
    assert_eq!(upgrade_tree_state(&dest), before);
    assert_eq!(fs::read(manifest).unwrap(), receipt);
    assert!(!f.0.join("state/app-operation-journal.toml").exists());

    // A shared text prefix without a shared path component is fine.
    fs::write(
        &meta,
        body.replace("rollback/child", "rollback-extra/child"),
    )
    .unwrap();
    f.run_expect_code(&["upgrade", "app/demo", "--yes"], 0);
    assert_eq!(fs::read(dest.join("prefs")).unwrap(), b"changed");
    assert_eq!(
        fs::read(dest.join("prefs.shine.rollback-extra/child")).unwrap(),
        b"extra"
    );
}

#[test]
fn app_install_preview_and_apply_reject_the_same_blocked_files() {
    for (target, reason) in [
        ("app-manifest.toml", "reserved for Shine state"),
        ("shell-manifest.toml", "reserved for Shine state"),
        ("app-operation-journal.toml", "reserved for Shine state"),
        ("app-lifecycle.lock", "reserved for Shine state"),
        ("config-write.lock", "reserved for Shine state"),
        ("trust.toml/child", "reserved for Shine state"),
        ("rendered", "reserved for Shell"),
        ("personal/directory", "regular file"),
        ("personal/blocked", "required as a directory"),
        ("personal/occupied", "backup path"),
        ("personal/moved", "upgrade app/"),
        ("personal/update", "rollback path"),
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let preset = state.join("presets/app/demo");
        fs::create_dir_all(&preset).unwrap();
        fs::create_dir_all(state.join("bin")).unwrap();
        fixture.cache_stable_version("state");
        fs::create_dir_all(state.join("personal")).unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let dest = toml::Value::String(state.to_string_lossy().into_owned()).to_string();
        let metadata = |name: &str| {
            fs::write(preset.join("shine.toml"), format!(
                "dest={dest}\n[permissions]\nschema_version=1\n[[files]]\nsource='data'\ntarget='{name}'\n"
            )).unwrap();
        };
        let run = |flag: &str| fixture.run(&["app", "install", "demo", flag]);
        metadata(target);
        fs::write(preset.join("data"), "original").unwrap();
        match target {
            "app-lifecycle.lock" => fs::write(state.join(target), "").unwrap(),
            "personal/directory" => fs::create_dir(state.join(target)).unwrap(),
            "personal/blocked" => {
                fs::create_dir(state.join("personal/blocked.shine.rollback")).unwrap()
            }
            "personal/occupied" => {
                fs::write(state.join(target), "personal").unwrap();
                fs::write(state.join(format!("{target}.shine.bak")), "backup").unwrap();
            }
            "personal/moved" | "personal/update" => {
                let installed = run("--yes");
                assert!(installed.status.success(), "{installed:?}");
                if target == "personal/moved" {
                    metadata("personal/new");
                } else {
                    fs::write(preset.join("data"), "changed").unwrap();
                    fs::write(state.join(format!("{target}.shine.rollback")), "keep").unwrap();
                }
            }
            _ => {}
        }
        let before = upgrade_tree_state(&fixture.0);
        for flag in ["--dry-run", "--yes"] {
            let output = run(flag);
            assert!(!output.status.success(), "{target} {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{target} {output:?}"
            );
            assert!(!String::from_utf8_lossy(&output.stdout).contains("would install"));
            assert_eq!(upgrade_tree_state(&fixture.0), before, "{target}");
        }
    }
}

#[test]
fn app_install_preview_and_unchanged_install_keep_distinct_counts() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/app/demo");
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&preset).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let dest = toml::Value::String(destination.to_string_lossy().into_owned()).to_string();
    let metadata = format!(
        "metadata_schema_version = 2\ndest = {dest}\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'one.txt'\n"
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(preset.join("one.txt"), "one").unwrap();
    let preview = fixture.run(&["app", "install", "demo", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    let stdout = String::from_utf8_lossy(&preview.stdout);
    assert!(
        stdout.contains("1 file available") && stdout.contains("1 would install"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("skipped") && !stdout.contains("Done"),
        "{stdout}"
    );
    assert!(!destination.exists());
    assert!(!state.join("app-manifest.toml").exists());
    let installed = fixture.run(&["app", "install", "demo", "--yes"]);
    assert!(installed.status.success(), "{installed:?}");
    let receipt = fs::read(state.join("app-manifest.toml")).unwrap();
    let unchanged = fixture.run(&["app", "install", "demo", "--yes"]);
    assert!(unchanged.status.success(), "{unchanged:?}");
    let unchanged_stdout = String::from_utf8_lossy(&unchanged.stdout);
    assert!(
        unchanged_stdout.contains("1 skipped") && !unchanged_stdout.contains("would install"),
        "{unchanged_stdout}"
    );
    fs::write(
        preset.join("shine.toml"),
        format!("{metadata}[[files]]\nsource = 'two.txt'\n"),
    )
    .unwrap();
    fs::write(preset.join("two.txt"), "two").unwrap();
    let preview = fixture.run(&["app", "install", "demo", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    let stdout = String::from_utf8_lossy(&preview.stdout);
    assert!(
        stdout.contains("2 files available")
            && !stdout.contains("skipped")
            && stdout.contains("2 would install"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Preview") && !stdout.contains("Done"),
        "{stdout}"
    );
    assert_eq!(fs::read(state.join("app-manifest.toml")).unwrap(), receipt);
    assert_eq!(fs::read(destination.join("one.txt")).unwrap(), b"one");
    assert!(!destination.join("two.txt").exists());
}

#[cfg(unix)]
#[test]
fn stderr_warning_color_follows_its_own_terminal_and_no_color() {
    for stderr_terminal in [false, true] {
        for no_color in [false, true] {
            let fixture = Fixture::new();
            let mut command = fixture.command();
            command
                .args(["env", "get", "SHINE_OUTPUT_TEST_MISSING"])
                .env("TERM", "xterm-256color")
                .env_remove("NO_COLOR")
                .env_remove("FORCE_COLOR")
                .env_remove("CLICOLOR_FORCE");
            if no_color {
                command.env("NO_COLOR", "1");
            }
            let (output, terminal) = output_with_terminal(command, !stderr_terminal);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let warning = if stderr_terminal {
                &terminal
            } else {
                &output.stderr
            };
            let warning = String::from_utf8_lossy(warning);
            assert!(
                warning.contains("SHINE_OUTPUT_TEST_MISSING is not set"),
                "{warning}"
            );
            assert_eq!(
                warning.contains("\x1b["),
                stderr_terminal && !no_color,
                "{warning:?}"
            );
        }
    }
}

#[test]
fn app_install_early_error_is_not_suppressed_as_already_reported() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/app/demo");
    fs::create_dir_all(&preset).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    fs::write(preset.join("shine.toml"), "metadata_schema_version = 2\ndest = '~'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.txt'\n").unwrap();
    fs::write(preset.join("config.txt"), "managed").unwrap();
    let future_receipt = b"schema_version = 999\n";
    fs::write(state.join("app-manifest.toml"), future_receipt).unwrap();
    let output = fixture.run(&["app", "install", "demo", "--yes"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error:") && stderr.contains("newer than this Shine supports"),
        "{stderr}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("Done") && !stdout.contains("Install incomplete"),
        "{stdout}"
    );
    assert_eq!(
        fs::read(state.join("app-manifest.toml")).unwrap(),
        future_receipt
    );
    assert!(!fixture.0.join("home/config.txt").exists());
}

#[test]
fn task_info_aligns_values_with_and_without_working_directory() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let cwd = toml::Value::String(fixture.0.to_string_lossy().into_owned()).to_string();
    for fixed in [false, true] {
        let cwd_line = if fixed {
            format!("cwd = {cwd}\n")
        } else {
            String::new()
        };
        fs::write(
            state.join("tasks.toml"),
            format!("[tasks.build]\ncommand = ['cargo', 'build']\n{cwd_line}"),
        )
        .unwrap();
        let output = fixture.run_no_color(&["task", "info", "build"]);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(lines[0], "Task        build");
        assert_eq!(
            lines[1],
            if cfg!(windows) {
                "Command     & 'cargo' build"
            } else {
                "Command     cargo build"
            }
        );
        assert_eq!(lines.len(), if fixed { 3 } else { 2 });
        if fixed {
            assert!(lines[2].starts_with("Working dir "), "{text}");
        }
    }
}

#[cfg(target_os = "macos")]
mod task_zsh_preview {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn check_external_program(program: &str) {
        let fixture = Fixture::new();
        let bin = fixture.0.join("bin");
        fs::create_dir(&bin).unwrap();
        let path =
            std::env::join_paths([bin.as_path(), "/usr/bin".as_ref(), "/bin".as_ref()]).unwrap();
        let executable = bin.join(program);
        fs::write(
            &executable,
            format!("#!/bin/sh\nprintf 'external-{program}:%s\\n' \"$@\"\nexit 23\n"),
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let run = |args: &[&str]| {
            fixture
                .command()
                .env("PATH", &path)
                .env("NO_COLOR", "1")
                .args(args)
                .output()
                .unwrap()
        };
        let saved = run(&[
            "task",
            "save",
            "probe",
            "--",
            program,
            "two words",
            "$HOME",
            "",
        ]);
        assert!(saved.status.success(), "{saved:?}");
        let direct = run(&["run", "probe"]);
        assert_eq!(direct.status.code(), Some(23), "{direct:?}");
        assert_eq!(
            direct.stdout,
            format!(
                "external-{program}:two words\nexternal-{program}:$HOME\nexternal-{program}:\n"
            )
            .as_bytes()
        );

        let info = run(&["task", "info", "probe"]);
        assert!(info.status.success(), "{info:?}");
        let preview = std::str::from_utf8(&info.stdout)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("Command "))
            .unwrap()
            .trim_start();
        let copied = fixture
            .configure(Command::new("/bin/zsh"))
            .env("PATH", &path)
            .args(["-f", "-c", preview])
            .output()
            .unwrap();
        assert_eq!(copied.status.code(), direct.status.code(), "{copied:?}");
        assert_eq!(copied.stdout, direct.stdout);
    }

    #[test]
    fn echo_uses_the_external_program_over_the_builtin() {
        check_external_program("echo");
    }

    #[test]
    fn repeat_uses_the_external_program_over_the_keyword() {
        check_external_program("repeat");
    }

    #[test]
    fn external_programs_override_zsh_builtins_and_precommand_modifiers() {
        for program in ["printf", "pwd", "[", "noglob", "-"] {
            check_external_program(program);
        }
    }

    #[test]
    fn assignment_like_program_is_executed_by_name() {
        check_external_program("MODE=test");
    }
}

#[cfg(unix)]
#[test]
fn task_displays_execute_reserved_program_names_with_original_argv_and_exit_status() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let bin = fixture.0.join("bin");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    // Save/list/info run version checks; keep this regression independent of GitHub releases.
    let update_cache = state.join("update-check.json");
    let cached_version = serde_json::to_vec(&serde_json::json!({
        "latest_version": CACHED_STABLE_VERSION,
        "checked_at_unix_secs": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs(),
    }))
    .unwrap();
    fs::write(&update_cache, &cached_version).unwrap();
    let mut paths = vec![bin.clone()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths).unwrap();
    let args = [
        "",
        "two words",
        "it's",
        "$HOME",
        "`literal`",
        "MODE=test",
        "--mode=prod",
        "=git",
        "=shine-missing-preview-command",
        "if",
    ];
    let expected = format!("{}\0", args.join("\0")).into_bytes();
    for program in ["if", "then", "time", "MODE=test"] {
        let executable = bin.join(program);
        fs::write(&executable, "#!/bin/sh\nprintf '%s\\0' \"$@\"\nexit 7\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let saved = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["task", "save", "literal", "--force", "--", program])
            .args(args)
            .output()
            .unwrap();
        assert!(saved.status.success(), "{saved:?}");
        let saved_text = String::from_utf8(saved.stdout).unwrap();
        let display = saved_text.lines().nth(1).unwrap();
        let manifest = fs::read(state.join("tasks.toml")).unwrap();
        for (command, prefix) in [("info", "Command"), ("list", "literal")] {
            let mut query = fixture.command();
            query.env("NO_COLOR", "1").args(["task", command]);
            if command == "info" {
                query.arg("literal");
            }
            let output = query.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            let text = String::from_utf8(output.stdout).unwrap();
            assert_eq!(
                text.lines()
                    .find_map(|line| line.strip_prefix(prefix))
                    .unwrap()
                    .trim(),
                display
            );
        }
        for invocation in [&["task", "run", "literal"][..], &["run", "literal"]] {
            let direct = fixture
                .command()
                .env("NO_COLOR", "1")
                .env("PATH", &path)
                .args(invocation)
                .output()
                .unwrap();
            assert_eq!(direct.status.code(), Some(7), "{direct:?}");
            assert_eq!(direct.stdout, expected);
            assert_eq!(
                String::from_utf8(direct.stderr).unwrap(),
                format!("Running literal: {display}\n")
            );
        }
        for (shell, flags) in [
            ("/bin/sh", &["-c"][..]),
            #[cfg(target_os = "macos")]
            ("/bin/zsh", &["-f", "-c"]),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            ("/bin/bash", &["--noprofile", "--norc", "-c"]),
        ] {
            let copied = fixture
                .configure(Command::new(shell))
                .env("PATH", &path)
                .env_remove("BASH_ENV")
                .args(flags)
                .arg(display)
                .output()
                .unwrap();
            assert_eq!(copied.status.code(), Some(7), "{shell}: {copied:?}");
            assert_eq!(copied.stdout, expected, "{shell}: {display}");
            assert!(copied.stderr.is_empty(), "{shell}: {copied:?}");
        }
        assert_eq!(fs::read(state.join("tasks.toml")).unwrap(), manifest);
        assert_eq!(fs::read(&update_cache).unwrap(), cached_version);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sys_profile_reports_attention_and_noop_without_changing_exit_policy() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/sys/macos");
    fs::create_dir_all(&preset).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    fs::write(fixture.0.join("home/.tool-present"), "present").unwrap();
    fs::write(preset.join("shine.toml"), "version = 2\n[[items]]\nid = 'tool'\nlabel = 'Tool'\npermissions = { schema_version = 1 }\ndetect = { kind = 'path', path = '$HOME/.tool-present' }\ninstall = { kind = 'package', provider = 'homebrew', package = 'tool' }\n[[items.shell]]\nshells = ['zsh']\nphase = 'post'\npath = '$HOME/.tool/bin'\n").unwrap();
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("SHELL", "/bin/zsh")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let startup = fixture.0.join("home/.zshrc");
    let malformed = b"# >>> shine macos sys pre >>>\n# personal\n";
    fs::write(&startup, malformed).unwrap();
    let blocked = run(&["sys", "enable", "tool", "--dry-run"]);
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("incomplete Sys profile block"));
    assert_eq!(fs::read(&startup).unwrap(), malformed);
    fs::remove_file(startup).unwrap();
    let denied = run(&["sys", "enable", "tool"]);
    assert!(!denied.status.success(), "{denied:?}");
    assert_stderr_contains(&denied, "approval requires");
    let profile = fixture.0.join("home/.shine/profile");
    assert!(!profile.exists());
    assert!(!state.join("sys-manifest.toml").exists());
    assert!(!fixture.0.join("home/.zshrc").exists());
    let preview = run(&["sys", "enable", "tool", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_stdout_contains(&preview, "[dry-run] sys/tool: would enable");
    assert!(!profile.exists());
    assert!(!state.join("sys-manifest.toml").exists());
    assert!(!fixture.0.join("home/.zshrc").exists());
    let enabled = run(&["sys", "enable", "tool", "--yes"]);
    assert!(enabled.status.success(), "{enabled:?}");
    assert_stdout_contains(&enabled, "shell integration enabled");
    let again = run(&["sys", "enable", "tool", "--yes"]);
    assert!(again.status.success(), "{again:?}");
    assert_stdout_contains(&again, "shell integration already enabled");
    for (action, state) in [
        ("enable", "already enabled"),
        ("disable", "already disabled"),
    ] {
        if action == "disable" {
            assert!(run(&["sys", "disable", "tool", "--yes"]).status.success());
        }
        let preview = run(&["sys", action, "tool", "--dry-run"]);
        assert!(preview.status.success(), "{preview:?}");
        let text = String::from_utf8(preview.stdout).unwrap();
        assert!(text.contains(state), "{text}");
        assert!(
            !text.contains("shine.rollback") && !text.contains("sys-operation-journal.toml"),
            "{text}"
        );
    }
    assert!(run(&["sys", "enable", "tool", "--yes"]).status.success());
    let active = profile.join("macos-sys.post.sh");
    fs::write(&active, "edited").unwrap();
    assert!(
        run(&["sys", "disable", "tool", "--dry-run"])
            .status
            .success()
    );
    assert_eq!(fs::read(&active).unwrap(), b"edited");
    assert!(run(&["sys", "disable", "tool", "--yes"]).status.success());
    assert!(!active.exists() && !profile.join("macos-sys.post.new.sh").exists());
}

#[test]
fn theme_quiet_preserves_config_errors_and_keeps_stdout_clean() {
    let (fixture, state) = Fixture::with_empty_state();
    let malformed = "TOKEN = \"PRIVATE_THEME_CONFIG_CANARY_UNCLOSED\n";
    fs::write(state.join("config.toml"), malformed).unwrap();
    let output = fixture
        .command()
        .args(["theme", "sync", "--quiet"])
        .env("SHINE_TERMINAL_THEME", "dark")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_stderr_contains(&output, "TOML parse error");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE_THEME_CONFIG_CANARY"));
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        malformed
    );
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
}

#[test]
fn theme_quiet_exports_to_stdout_without_initializing_state() {
    let fixture = Fixture::new();
    let output = fixture
        .command()
        .args(["theme", "sync", "--quiet"])
        .env("SHINE_TERMINAL_THEME", "dark")
        .env("BAT_THEME", "user-choice")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("SHINE_TERMINAL_THEME"), "{output:?}");
    assert!(stdout.contains("dark"), "{output:?}");
    assert!(!stdout.contains("BAT_THEME"), "{output:?}");
    assert!(!fixture.0.join("state").exists());
}

#[test]
fn self_install_saves_user_destination_with_invalid_env_sidecar() {
    let fixture = Fixture::new();
    let project = fixture.0.join("shine.config.toml");
    let state = fixture.0.join("state");
    let global = "schema_version = 3\nself_install_dest = 'other/shine'\n";
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("config.toml"), global).unwrap();
    let legacy = "self_install_dest = 'legacy/shine'\n# project settings\n";
    fs::write(&project, legacy).unwrap();
    fs::write(state.join("shine.env.toml"), "INVALID = [").unwrap();
    fs::write(fixture.0.join("shine.env.toml"), "INVALID = [").unwrap();
    let work = fixture.0.join("child");
    fs::create_dir(&work).unwrap();
    let output = fixture.run_in(&work, &["self", "install", "--dest", "installed-shine"]);
    assert!(output.status.success(), "{output:?}");
    let dest = work.join("installed-shine");
    assert!(dest.is_file());
    let config: toml::Table =
        toml::from_str(&fs::read_to_string(state.join("config.toml")).unwrap()).unwrap();
    assert_eq!(
        fs::canonicalize(config["self_install_dest"].as_str().unwrap()).unwrap(),
        fs::canonicalize(dest).unwrap()
    );
    assert!(state.join("self-installed.json").is_file());
    assert_eq!(fs::read_to_string(project).unwrap(), legacy);
}

#[test]
fn self_upgrade_preserves_error_chain_without_printing_credentials() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "[broken").unwrap();
    fs::create_dir_all(fixture.0.join("state")).unwrap();
    fs::write(fixture.0.join("state/config.toml"), "schema_version = 3\n").unwrap();
    fs::write(fixture.0.join("state/shine.env.toml"), "INVALID = [").unwrap();
    // Cargo can hard-link the test executable. Use a standalone program
    // so upgrade reaches the release check after validating its destination.
    let binary = fixture
        .0
        .join(if cfg!(windows) { "shine.exe" } else { "shine" });
    fs::copy(env!("CARGO_BIN_EXE_shine"), &binary).unwrap();
    // Preview goes directly to the API, so invalid header bytes fail before a request.
    let output = fixture
        .configure(Command::new(&binary))
        .args(["self", "upgrade", "--channel", "preview"])
        .env("GITHUB_TOKEN", "fixture-secret\ninvalid")
        .env_remove("GH_TOKEN")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for message in [
        "Upgrade failed",
        "invalid GitHub token header",
        "failed to parse header value",
    ] {
        assert!(stderr.contains(message), "{output:?}");
    }
    assert!(!stderr.contains("fixture-secret"), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Checking for preview upgrades"),
        "{output:?}"
    );
    assert!(!stdout.contains("Upgraded shine"), "{output:?}");
    assert!(!stdout.contains("fixture-secret"), "{output:?}");
}

#[test]
fn preset_link_warning_matches_project_and_environment_source_selection() {
    for (project, env_presets, warns, selected) in [
        (false, None, false, "linked-source"),
        (true, None, false, "linked-source"),
        (true, Some(""), false, "linked-source"),
        (true, Some("env"), true, "env-source"),
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let project_dir = fixture.0.join("project");
        let linked = fixture.0.join("linked");
        let env_source = fixture.0.join("env-source");
        fs::create_dir_all(&project_dir).unwrap();
        let script = if cfg!(windows) { "run.ps1" } else { "run.sh" };
        for (source, category) in [
            (state.join("presets"), "state-source"),
            (linked.clone(), "linked-source"),
            (env_source.clone(), "env-source"),
        ] {
            let category = source.join("shell").join(category);
            fs::create_dir_all(&category).unwrap();
            fs::write(
                category.join("shine.toml"),
                format!("[[files]]\nsource = '{script}'\n"),
            )
            .unwrap();
            fs::write(category.join(script), "# inspection only\n").unwrap();
        }
        let global_config = "schema_version = 3\n# retain global settings\ncustom = 'keep'\n";
        fs::write(state.join("config.toml"), global_config).unwrap();
        if project {
            fs::write(
                project_dir.join("shine.config.toml"),
                "# retain project settings\ncustom = 'keep'\npresets_dir = 'old-source'\n",
            )
            .unwrap();
        }
        let command = || {
            let mut command = fixture.command();
            if project {
                command.current_dir(&project_dir);
            }
            if let Some(value) = env_presets {
                command.env(
                    "SHINE_PRESETS",
                    if value.is_empty() {
                        PathBuf::new()
                    } else {
                        env_source.clone()
                    },
                );
            }
            command
        };
        let output = command()
            .args(["preset", "link", "--live"])
            .arg(&linked)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.contains("Warning:"), warns, "{output:?}");
        assert!(stdout.contains("Shell mode: live"), "{output:?}");
        let config_path = state.join("config.toml");
        let saved = fs::read(&config_path).unwrap();
        let config: toml::Table = toml::from_str(std::str::from_utf8(&saved).unwrap()).unwrap();
        assert_eq!(
            PathBuf::from(config["presets_dir"].as_str().unwrap()),
            fs::canonicalize(&linked).unwrap()
        );
        assert_eq!(config["external_shell_mode"].as_str(), Some("live"));
        assert_eq!(config["custom"].as_str(), Some("keep"));
        let list = command().args(["shell", "list"]).output().unwrap();
        assert_eq!(list.status.code(), Some(0), "{list:?}");
        assert!(list.stderr.is_empty(), "{list:?}");
        assert_stdout_contains(&list, selected);
        assert_eq!(fs::read(config_path).unwrap(), saved);
        if project {
            assert_eq!(
                fs::read(project_dir.join("shine.config.toml")).unwrap(),
                b"# retain project settings\ncustom = 'keep'\npresets_dir = 'old-source'\n"
            );
        }
        for (source, category) in [
            (state.join("presets"), "state-source"),
            (linked, "linked-source"),
            (env_source, "env-source"),
        ] {
            assert_eq!(
                fs::read(source.join("shell").join(category).join(script)).unwrap(),
                b"# inspection only\n"
            );
        }
        assert!(!state.join("shell-manifest.toml").exists());
        assert!(!state.join("installed").exists());
        assert!(!state.join("trust.toml").exists());
    }
}

#[test]
fn user_preset_link_persists_snapshot_across_reload_in_a_project() {
    let fixture = Fixture::new();
    let project = fixture.0.join("project");
    let state = fixture.0.join("state");
    fs::create_dir_all(project.join("source")).unwrap();
    fs::create_dir_all(&state).unwrap();
    let global_config = "schema_version = 3\nexternal_shell_mode = 'live'\n";
    fs::write(state.join("config.toml"), global_config).unwrap();
    let project_config = project.join("shine.config.toml");
    fs::write(&project_config, "presets_dir = 'source'\n").unwrap();
    let run = |args: &[&str]| {
        let output = fixture.run_in(&project, args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    assert!(run(&["preset", "link", "source"]).contains("Shell mode: snapshot"));
    assert!(run(&["shell", "list"]).contains("snapshot ·"));
    assert!(run(&["preset", "link", "source"]).contains("already linked"));
    run(&["preset", "unlink"]);
    assert_eq!(
        fs::read_to_string(project_config).unwrap(),
        "presets_dir = 'source'\n"
    );
    let saved: toml::Table =
        toml::from_str(&fs::read_to_string(state.join("config.toml")).unwrap()).unwrap();
    assert!(!saved.contains_key("presets_dir"));
    assert!(!saved.contains_key("external_shell_mode"));
}

#[test]
fn user_tilde_prefixed_overlay_resolves_from_config_even_in_legacy_projects() {
    let fixture = Fixture::new();
    let project = fixture.0.join("project");
    let child = project.join("child");
    let state = fixture.0.join("state");
    for (dir, value) in [(&project, "project"), (&child, "child"), (&state, "user")] {
        let overlay = dir.join("~shared");
        fs::create_dir_all(&overlay).unwrap();
        fs::write(
            overlay.join("shine.env.toml"),
            format!("MARKER = '{value}'\n"),
        )
        .unwrap();
    }
    fs::write(
        project.join("shine.config.toml"),
        "presets_overlay_dir = '~shared'\n",
    )
    .unwrap();
    fs::write(state.join("config.toml"), "presets_overlay_dir='~shared'\n").unwrap();
    for dir in [&project, &child] {
        let output = fixture.run_in(dir, &["env", "get", "MARKER"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), "user");
    }
}

#[test]
fn preset_unlink_preserves_unrelated_proxy_tables_byte_for_byte() {
    let (fixture, state) = Fixture::with_empty_state();
    let path = state.join("config.toml");
    let schema = "schema_version = 3\n";
    let link = "presets_dir = 'source'\nexternal_shell_mode = 'live'\n";
    let proxies = r#"
# Development proxy
[[env_proxy]]  # first rule
  command = 'demo'  # local wrapper
  with = [
    "REGION", # forward the default
  ]

# Production proxy
[[env_proxy]]  # second rule
  with = ['REGION=DEPLOY_REGION']  # rename for deploy
  enabled = false
  command = "deploy"  # requires opt-in
"#;
    for env in [
        "\n[env]\n  REGION = 'west'  # shared default\n",
        "\n# User overrides\n[env] # add settings here\n",
    ] {
        fs::write(&path, format!("{schema}{link}{env}{proxies}")).unwrap();
        fixture.run_expect_code(&["preset", "unlink"], 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{schema}{env}{proxies}")
        );
    }
}

#[test]
fn preset_unlink_writes_only_when_the_user_has_link_settings() {
    use cap_fs_ext::MetadataExt;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let project = fixture.0.join("project");
    fs::create_dir_all(project.join("source")).unwrap();
    fs::write(project.join("shine.config.toml"), "bad=[").unwrap();
    fs::create_dir_all(fixture.0.join("state")).unwrap();
    let path = fixture.0.join("state/config.toml");
    let snapshot = || {
        let file = fs::File::open(&path).unwrap();
        let id = cap_std::fs::Metadata::from_file(&file).unwrap();
        let meta = file.metadata().unwrap();
        (
            fs::read(&path).unwrap(),
            id.dev(),
            id.ino(),
            meta.permissions(),
            meta.modified().unwrap(),
        )
    };
    let unlink = || {
        let output = fixture
            .command()
            .current_dir(&project)
            .env("NO_COLOR", "1")
            .args(["preset", "unlink"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let retained = "# keep this comment\ncustom = 'keep' # keep inline comment\n";
    for keys in [
        "",
        "presets_dir = 'source'\n",
        "external_shell_mode = 'live'\n",
        "presets_dir = 'source'\nexternal_shell_mode = 'live'\n",
    ] {
        fs::write(&path, format!("{retained}{keys}")).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        if !keys.is_empty() {
            let message = unlink();
            assert!(
                message.contains("removed from the user config"),
                "{message}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), retained, "{keys}");
        }
        let before = snapshot();
        let message = unlink();
        assert_eq!(snapshot(), before, "{keys:?}");
        assert_eq!(
            message.trim(),
            "No preset link is configured in the user config."
        );
    }
}

#[test]
fn preset_unlink_reports_saved_scope_without_promising_the_next_source() {
    for (project, config_env, presets_env, selected) in [
        (false, true, false, Some("state-source")),
        (true, true, true, Some("env-source")),
        (true, false, false, None),
        (false, false, false, None),
    ] {
        let fixture = Fixture::new();
        let state = fixture
            .0
            .join(if config_env { "state" } else { "home/.shine" });
        let project_dir = fixture.0.join("project");
        let global_source = fixture.0.join("global-source");
        let env_source = fixture.0.join("env-source");
        fs::create_dir_all(&project_dir).unwrap();
        let script = if cfg!(windows) { "run.ps1" } else { "run.sh" };
        for (source, category) in [
            (state.join("presets"), "state-source"),
            (global_source.clone(), "global-source"),
            (env_source.clone(), "env-source"),
        ] {
            let category = source.join("shell").join(category);
            fs::create_dir_all(&category).unwrap();
            fs::write(
                category.join("shine.toml"),
                format!("[[files]]\nsource = '{script}'\n"),
            )
            .unwrap();
            fs::write(category.join(script), "# inspection only\n").unwrap();
        }
        let global_config = format!(
            "schema_version = 3\n# retained\ncustom = 'keep'\nexternal_shell_mode = 'live'\npresets_dir = {}\n",
            toml::Value::String(global_source.to_string_lossy().into_owned())
        );
        fs::write(state.join("config.toml"), &global_config).unwrap();
        if project {
            fs::write(project_dir.join("shine.config.toml"), "# retained\ncustom = 'keep'\npresets_dir = 'local-source'\nexternal_shell_mode = 'live'\n").unwrap();
        }
        let command = || {
            let mut command = fixture.command();
            if project {
                command.current_dir(&project_dir);
            }
            if !config_env {
                command.env_remove("SHINE_CONFIG_DIR");
            }
            if presets_env {
                command.env("SHINE_PRESETS", &env_source);
            }
            command
        };
        let output = command().args(["preset", "unlink"]).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("removed from the user config"),
            "{output:?}"
        );
        assert!(
            stdout.contains("SHINE_PRESETS and SHINE_CONFIG_DIR still apply on the next run."),
            "{output:?}"
        );
        assert!(
            !stdout.contains("Built-in embedded presets will be used"),
            "{output:?}"
        );
        let config_path = state.join("config.toml");
        let saved = fs::read_to_string(&config_path).unwrap();
        let config: toml::Table = toml::from_str(&saved).unwrap();
        assert!(!config.contains_key("presets_dir"));
        assert_eq!(config["custom"].as_str(), Some("keep"));
        assert!(saved.contains("# retained"));
        assert_ne!(
            config
                .get("external_shell_mode")
                .and_then(toml::Value::as_str),
            Some("live")
        );
        let list = command().args(["shell", "list"]).output().unwrap();
        assert_eq!(list.status.code(), Some(0), "{list:?}");
        assert!(list.stderr.is_empty(), "{list:?}");
        let stdout = String::from_utf8_lossy(&list.stdout);
        if let Some(category) = selected {
            assert!(stdout.contains(category), "{list:?}");
        } else {
            assert!(stdout.contains("built-in"), "{list:?}");
            assert!(!stdout.contains("global-source"), "{list:?}");
        }
        assert_eq!(fs::read_to_string(config_path).unwrap(), saved);
        if project {
            assert_eq!(
                fs::read_to_string(project_dir.join("shine.config.toml")).unwrap(),
                "# retained\ncustom = 'keep'\npresets_dir = 'local-source'\nexternal_shell_mode = 'live'\n"
            );
        }
        for (source, category) in [
            (state.join("presets"), "state-source"),
            (global_source, "global-source"),
            (env_source, "env-source"),
        ] {
            assert_eq!(
                fs::read(source.join("shell").join(category).join(script)).unwrap(),
                b"# inspection only\n"
            );
        }
        assert!(!state.join("shell-manifest.toml").exists());
        assert!(!state.join("installed").exists());
        assert!(!state.join("trust.toml").exists());
    }
}

#[test]
fn overlay_unlink_preserves_project_and_source_files() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let global = fixture.0.join("global-overlay");
    let project = fixture.0.join("project");
    let local = project.join("local-overlay");
    for dir in [&state, &global, &local] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(global.join("marker"), "global").unwrap();
    fs::write(local.join("marker"), "project").unwrap();
    let global_config = format!(
        "schema_version = 3\npresets_overlay_dir = {}\n",
        toml::Value::String(global.to_string_lossy().into_owned())
    );
    fs::write(state.join("config.toml"), &global_config).unwrap();
    fs::write(
        project.join("shine.config.toml"),
        "# retained\ncustom = 'keep'\npresets_overlay_dir = 'local-overlay'\n",
    )
    .unwrap();
    let output = fixture.run_in(&project, &["preset", "overlay", "unlink"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("removed from the user config"),
        "{output:?}"
    );
    assert!(stdout.contains("base presets source"));
    assert!(
        !fs::read_to_string(state.join("config.toml"))
            .unwrap()
            .contains("presets_overlay_dir")
    );
    let project_config = fs::read_to_string(project.join("shine.config.toml")).unwrap();
    assert!(project_config.contains("# retained"));
    assert!(project_config.contains("custom = 'keep'"));
    assert!(project_config.contains("presets_overlay_dir"));
    let info = fixture.run_in(&project, &["preset", "overlay", "info"]);
    assert!(info.status.success(), "{info:?}");
    assert_stdout_contains(&info, "No presets overlay");
    assert_eq!(fs::read(global.join("marker")).unwrap(), b"global");
    assert_eq!(fs::read(local.join("marker")).unwrap(), b"project");
    let output = fixture.run(&["preset", "overlay", "unlink"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_stdout_contains(&output, "No presets overlay");
    assert_eq!(fs::read(global.join("marker")).unwrap(), b"global");
}

#[test]
fn export_initialization_preserves_a_missing_explicit_preset_source() {
    let f = Fixture::new();
    let source = f.0.join("selected-source");
    let result = f.run_with_presets(&source, &["preset", "export", "output"]);
    assert!(result.status.success(), "{result:?}");
    assert!(f.0.join("output/env.toml").is_file());
    assert!(f.0.join("state/config.toml").is_file());
    assert!(!source.exists());
    let result = f.run_with_presets(&source, &["env", "list"]);
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("selected-source"));
}

#[test]
fn forced_export_checks_ancestor_output_before_overwriting_an_input() {
    let f = Fixture::new();
    let out = f.0.join("out");
    let overlay = out.join("layer");
    fs::create_dir_all(overlay.join("layer")).unwrap();
    fs::write(overlay.join("settings.txt"), "first").unwrap();
    fs::write(overlay.join("layer/settings.txt"), "second").unwrap();
    fs::create_dir_all(f.0.join("state")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "presets_overlay_dir='../out/layer'",
    )
    .unwrap();
    #[cfg(unix)]
    let target = {
        std::os::unix::fs::symlink(&out, f.0.join("alias")).unwrap();
        "alias"
    };
    #[cfg(not(unix))]
    let target = "out";
    let failed = f.run_no_color(&["preset", "export", target, "--force"]);
    assert!(!failed.status.success(), "{failed:?}");
    assert_stderr_contains(&failed, "would overwrite overlay input");
    assert!(!f.0.join("state/bin").exists());
    assert!(!out.join("env.toml").exists());
    assert_eq!(fs::read(overlay.join("settings.txt")).unwrap(), b"first");
    assert_eq!(
        fs::read(overlay.join("layer/settings.txt")).unwrap(),
        b"second"
    );
    let safe = f.run_no_color(&["preset", "export", target]);
    assert!(safe.status.success(), "{safe:?}");
    assert_eq!(fs::read(out.join("settings.txt")).unwrap(), b"first");
    assert_eq!(fs::read(overlay.join("settings.txt")).unwrap(), b"first");
    fs::remove_file(overlay.join("layer/settings.txt")).unwrap();
    let disjoint = f.run_no_color(&["preset", "export", target, "--force"]);
    assert!(disjoint.status.success(), "{disjoint:?}");
    assert_eq!(fs::read(overlay.join("settings.txt")).unwrap(), b"first");
}

#[test]
fn export_skips_its_nested_destination_on_subsequent_runs() {
    let f = Fixture::new();
    let overlay = f.0.join("overlay");
    fs::create_dir_all(&overlay).unwrap();
    fs::write(overlay.join("marker"), "first").unwrap();
    fs::create_dir_all(f.0.join("state")).unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        "presets_overlay_dir='../overlay'",
    )
    .unwrap();

    let out = overlay.join("exports");
    let first = f.run_no_color(&["preset", "export", "overlay/exports"]);
    assert!(first.status.success(), "{first:?}");
    assert_eq!(fs::read(out.join("marker")).unwrap(), b"first");
    fs::write(overlay.join("marker"), "second").unwrap();
    fs::write(out.join("output-only"), "keep").unwrap();
    #[cfg(unix)]
    let target = {
        std::os::unix::fs::symlink(&out, f.0.join("output-alias")).unwrap();
        "output-alias"
    };
    #[cfg(not(unix))]
    let target = "overlay/exports";
    let second = f.run_no_color(&["preset", "export", target, "--force"]);
    assert!(second.status.success(), "{second:?}");
    assert_eq!(fs::read(out.join("marker")).unwrap(), b"second");
    assert_eq!(fs::read(out.join("output-only")).unwrap(), b"keep");
    assert!(!out.join("exports").exists());

    let catalog = overlay.join("env.toml");
    fs::write(&catalog, "# local catalog").unwrap();
    let in_place = f.run_no_color(&["preset", "export", "overlay", "--force"]);
    assert!(in_place.status.success(), "{in_place:?}");
    assert_eq!(fs::read(catalog).unwrap(), b"# local catalog");
}

#[test]
fn preset_export_stops_before_writing_when_the_overlay_cannot_be_enumerated() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let target = state.join("presets");
    let overlay = fixture.0.join("overlay");
    fs::create_dir(&state).unwrap();
    fs::write(
        state.join("config.toml"),
        format!(
            "schema_version = 3\npresets_overlay_dir = {}\n",
            toml::Value::String(overlay.to_string_lossy().into_owned())
        ),
    )
    .unwrap();
    let run = || fixture.run_no_color(&["preset", "export", "--force"]);
    let missing = run();
    assert!(!missing.status.success(), "{missing:?}");
    assert_stderr_contains(&missing, "opening preset overlay");
    assert!(!target.exists());

    let nested = overlay.join("shell/proxy");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("shine.toml"), "override").unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("env.toml"), "existing export").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o000)).unwrap();
    }
    #[cfg(windows)]
    let locked = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .open(&nested)
            .unwrap()
    };
    let denied = run();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(windows)]
    drop(locked);
    assert!(!denied.status.success(), "{denied:?}");
    assert_stderr_contains(&denied, "proxy");
    assert!(denied.stdout.is_empty(), "{denied:?}");
    assert_eq!(
        fs::read(target.join("env.toml")).unwrap(),
        b"existing export"
    );
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn preset_export_reports_overlay_sources_and_preserves_export_semantics() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let overlay = fixture.0.join("overlay");
    fs::create_dir_all(state.join("presets")).unwrap();
    fs::create_dir_all(&overlay).unwrap();
    fs::write(overlay.join("overlay-only.txt"), "overlay").unwrap();
    fs::write(state.join("presets/external-only.txt"), "external").unwrap();
    fs::create_dir_all(overlay.join(".Git")).unwrap();
    fs::write(overlay.join(".Git/HEAD"), "overlay ref").unwrap();
    fs::create_dir_all(overlay.join("nested")).unwrap();
    fs::write(overlay.join("nested/.git"), "gitdir: elsewhere").unwrap();
    fs::write(overlay.join(".gitignore"), "artifacts/").unwrap();
    for with_overlay in [false, true] {
        let mut config = "schema_version = 3\n".to_string();
        if with_overlay {
            config.push_str(&format!(
                "presets_overlay_dir = {}\n",
                toml::Value::String(overlay.to_string_lossy().into_owned())
            ));
        }
        fs::write(state.join("config.toml"), config).unwrap();
        let out = fixture
            .0
            .join(if cfg!(unix) {
                "export\nFORGED=export\r\t\u{1b}"
            } else {
                "export"
            })
            .join(if with_overlay { "merged" } else { "builtin" });
        fs::create_dir_all(out.join(".Git")).unwrap();
        fs::write(out.join(".Git/HEAD"), "destination ref").unwrap();
        let output = fixture
            .command()
            .args(["preset", "export", "--force"])
            .arg(&out)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Exporting built-in presets"), "{output:?}");
        assert!(!stdout.contains(['\r', '\t', '\u{1b}']), "{output:?}");
        if cfg!(unix) {
            assert!(
                stdout
                    .lines()
                    .next()
                    .unwrap()
                    .contains("export\\nFORGED=export\\r\\t\\u{1b}"),
                "{output:?}"
            );
        }
        assert_eq!(
            stdout.contains("with overlay overrides and additions"),
            with_overlay,
            "{output:?}"
        );
        assert_eq!(fs::read(out.join(".Git/HEAD")).unwrap(), b"destination ref");
        assert!(!out.join("nested/.git").exists());
        assert_eq!(out.join(".gitignore").exists(), with_overlay);
        assert_eq!(out.join("overlay-only.txt").exists(), with_overlay);
        assert!(out.join("shell/proxy/shine.toml").is_file());
        assert!(!out.join("external-only.txt").exists());
    }
}

#[test]
fn age_preflight_diagnostics_encode_fields_without_running_tools_or_exposing_plaintext() {
    let (fixture, state) = Fixture::with_empty_state();
    let missing = fixture.0.join("missing\nFORGED\r\t\u{1b}");
    let config = format!(
        "schema_version=3\nage_identity={}\n[env]\nINPUT='PRIVATE_INPUT'\nCIPHER='age:Zm9v'\n",
        toml::Value::String(missing.to_str().unwrap().into())
    );
    fs::write(state.join("config.toml"), &config).unwrap();
    for (args, reason) in [
        (
            vec![
                "env",
                "secret",
                "encrypt",
                "--backend",
                "age",
                "--recipient",
                "age1bad\nFORGED\r\t\u{1b}X",
                "--from",
                "INPUT",
            ],
            "recipient must not contain whitespace",
        ),
        (
            vec!["env", "secret", "decrypt", "CIPHER"],
            "age identity file not found",
        ),
    ] {
        let output = fixture
            .command()
            .env("PATH", fixture.0.join("no-external-tools"))
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(reason), "{stderr}");
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert!(stderr.contains(r"\nFORGED\r\t\u{1b}"), "{stderr}");
        assert!(!stderr.contains("PRIVATE_INPUT"));
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
        assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn phone_setup_notices_encode_paths_and_keep_manual_toml_and_pairing_state() {
    use std::os::unix::fs::PermissionsExt;
    let recipient = "age1phone1qypkk9737tsjcsj8lz7wdetr53q0yacr0kqjm6en5r62zw29mzvv99sa27n9c";
    for failure in [None, Some("reload"), Some("save")] {
        let fixture = display_path_fixture();
        let state = fixture.0.join("state");
        fs::create_dir(&state).unwrap();
        let config =
            "schema_version=3\nsecret_backend='gpg'\nage_recipients=['recovery-placeholder']\n";
        fs::write(state.join("config.toml"), config).unwrap();
        let stub = fixture
            .0
            .join("phone\nSTUB\r\t\u{1b}\\literal \"quote\" '中文'.txt");
        let contents = format!("# recipient: {recipient}\nAGE-PLUGIN-PHONE-1EXAMPLE\n");
        fs::write(&stub, &contents).unwrap();
        let bin = fixture.0.join("test-bin");
        fs::create_dir(&bin).unwrap();
        let payload = serde_json::json!({
            "schema_version": 1,
            "identity_path": stub,
            "recipient": recipient,
        });
        let program = bin.join("age-plugin-phone");
        let invalid = "bad = ['PRIVATE_CANARY'";
        let edit = if failure == Some("reload") {
            format!(
                "printf '%s' {} > \"$SHINE_CONFIG_DIR/config.toml\" || exit 12",
                shine_core::shell_quote::posix_single_quote(invalid)
            )
        } else if failure == Some("save") {
            // The lock becomes unusable after preflight, during pairing.
            "/bin/mkdir \"$SHINE_CONFIG_DIR/config-write.lock\" || exit 13".to_owned()
        } else {
            String::new()
        };
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf 'called\\n' >> \"$SHINE_TEST_CALLS\"\n{edit}\nprintf '%s\\n' {}\n",
                shine_core::shell_quote::posix_single_quote(&payload.to_string())
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let calls = fixture.0.join("calls");
        let output = fixture
            .command()
            .env("PATH", &bin)
            .env("NO_COLOR", "1")
            .env("RUST_BACKTRACE", "0")
            .env("RUST_LIB_BACKTRACE", "0")
            .env("SHINE_TEST_CALLS", &calls)
            .args([
                "env",
                "secret",
                "identity",
                "init",
                "--phone",
                "--recipient-type",
                "phone",
                "--label",
                "Review fixture",
            ])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(if failure.is_some() { 1 } else { 0 }),
            "{output:?}"
        );
        assert_eq!(fs::read_to_string(&calls).unwrap(), "called\n");
        assert_eq!(fs::read_to_string(&stub).unwrap(), contents);
        let saved = fs::read_to_string(state.join("config.toml")).unwrap();
        let identities = if let Some(action) = failure {
            assert!(output.stdout.is_empty());
            assert_eq!(saved, if action == "reload" { invalid } else { config });
            let stderr = String::from_utf8(output.stderr).unwrap();
            let (notice, value) = stderr.split_once("\n\n").unwrap();
            assert!(notice.contains(&format!("could not {action}")), "{notice}");
            assert!(notice.contains("pairing remains active; do not start another setup"));
            assert!(!stderr.contains("PRIVATE_CANARY") && !stderr.contains("retry the command"));
            assert!(
                !notice.contains(['\r', '\t', '\u{1b}']) && !notice.contains("\nFORGED"),
                "{notice:?}"
            );
            // Use the exact printed value in a repaired config and reopen the stub in a new CLI.
            let repaired = format!("{config}age_identities = [{value}]\n");
            fs::write(state.join("config.toml"), &repaired).unwrap();
            let listed = fixture
                .command()
                .env("PATH", &bin)
                .env("NO_COLOR", "1")
                .env("SHINE_TEST_CALLS", &calls)
                .args(["env", "secret", "identity", "list"])
                .output()
                .unwrap();
            assert!(
                listed.status.success() && listed.stderr.is_empty(),
                "{listed:?}"
            );
            assert!(
                String::from_utf8(listed.stdout)
                    .unwrap()
                    .ends_with(&format!("  {recipient}\n"))
            );
            assert_eq!(fs::read_to_string(&calls).unwrap(), "called\n");
            repaired.parse::<toml::Table>().unwrap()
        } else {
            assert!(output.stderr.is_empty());
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(!stdout.contains(['\r', '\t', '\u{1b}']), "{stdout:?}");
            assert!(!stdout.contains("\nFORGED") && !stdout.contains("\nSTUB"));
            assert!(
                stdout.contains(r#"phone\nSTUB\r\t\u{1b}\literal "quote" '中文'.txt"#),
                "{stdout}"
            );
            assert!(stdout.contains(&format!("  recipient: {recipient}\n")));
            let saved = saved.parse::<toml::Table>().unwrap();
            assert_eq!(saved["secret_backend"].as_str(), Some("gpg"));
            assert_eq!(
                saved["age_recipients"][0].as_str(),
                Some("recovery-placeholder")
            );
            saved
        };
        assert_eq!(identities["age_identities"][0].as_str(), stub.to_str());
    }
}

#[test]
fn creation_preflight_errors_encode_paths_without_replacing_files_or_configuration() {
    let (fixture, state) = Fixture::with_empty_state();
    let config = "schema_version=3\n";
    fs::write(state.join("config.toml"), config).unwrap();
    let blocked = fixture.0.join(if cfg!(unix) {
        "blocked\nFORGED\r\t\u{1b}"
    } else {
        "blocked中文"
    });
    fs::write(&blocked, "PRIVATE_CONTENT_MUST_NOT_BE_PRINTED").unwrap();
    for (args, path, reason) in [
        (
            vec!["env", "secret", "identity", "init", "--output"],
            blocked.clone(),
            "already exists; pass --force",
        ),
        (
            vec!["env", "secret", "identity", "init", "--output"],
            blocked.join("identity.txt"),
            "creating",
        ),
        (
            vec!["preset", "export"],
            blocked.clone(),
            "creating export directory",
        ),
    ] {
        let output = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(&args)
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(
            !text.contains("\nFORGED") && !text.contains("PRIVATE_CONTENT_MUST_NOT_BE_PRINTED")
        );
        assert_eq!(
            fs::read_to_string(&blocked).unwrap(),
            "PRIVATE_CONTENT_MUST_NOT_BE_PRINTED"
        );
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
        assert!(text.contains("blocked"), "{text}");
        assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    }
    let output = fixture.run_no_color(&[
        "env",
        "secret",
        "identity",
        "init",
        "--touch-id",
        "--access-control",
        "bad\nFORGED\r\t\u{1b}",
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    if cfg!(target_os = "macos") {
        assert!(
            text.contains(r#"unknown --access-control "bad\nFORGED\r\t\u{1b}""#),
            "{text}"
        );
    } else {
        assert!(
            text.contains("Secure Enclave identities require macOS"),
            "{text}"
        );
    }
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
    assert!(!state.join("age").exists());
}

#[path = "support/directory_link.rs"]
mod directory_link;
use directory_link::link_directory as mirror_directory_link;

#[cfg(unix)]
#[test]
fn f09_file_group_interrupt_during_explicit_identity_review_needs_no_input() {
    use std::os::unix::{fs::PermissionsExt, process::ExitStatusExt};
    use std::time::{Duration, Instant};
    let f = Fixture::with_cached_version();
    let caller = f.0.join("caller");
    let owner = f.0.join("owner");
    fs::create_dir(&caller).unwrap();
    fs::create_dir(&owner).unwrap();
    fs::write(f.0.join("state/config.toml"), "schema_version=3\n").unwrap();
    // Only the caller supplies the age mapping. Only the owner requires review.
    fs::write(
        caller.join("shine.config.toml"),
        "[env]\nTOKEN_SECRET='age:YQ=='\n",
    )
    .unwrap();
    fs::write(owner.join("shine.config.toml"), "age_identity='legacy'").unwrap();
    fs::write(owner.join("shine.workspace.toml"),"version=3\n[env]\ndefault_mode='dev'\n[[file_groups.keys.files]]\nsource='key.enc'\ntarget='key'\n").unwrap();
    // Structural GPG packet for the file, age only for the explicit mapping.
    fs::write(owner.join("key.enc"), "wQoDAAAAAAAAAAAB0gEB").unwrap();
    let tools = f.0.join("tmp");
    let log = f.0.join("calls");
    for (name, body) in [
        ("age", "exit 9"),
        ("gpg", "printf file"),
        ("target", "test -s ../owner/key"),
    ] {
        let path = tools.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\necho {name} >> \"$LOG\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let run = |with: bool| {
        let mut cmd = f.command();
        cmd.current_dir(&caller);
        cmd.env(
            "PATH",
            std::env::join_paths(
                std::iter::once(tools.clone())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap(),
        )
        .env("LOG", &log)
        .args([
            "env",
            "run",
            "--workspace",
            "../owner/shine.workspace.toml",
            "--file-group",
            "keys",
        ]);
        if with {
            cmd.args(["--with", "TOKEN"]);
        }
        cmd.args(["--", "target"]);
        cmd
    };
    let mut sent = None;
    let mut stalled = None;
    let (status, text, _) = run_terminal_review_with_pid(run(true), false, |text, pid| {
        if !text.contains("Use these identities for this invocation?") {
            return None;
        }
        if let Some(start) = sent {
            if stalled.is_none() && Instant::now().duration_since(start) > Duration::from_secs(3) {
                stalled = Some(run(false).output().unwrap());
                return Some(b"n\n"); // Unblock a regressed process before reporting the failure.
            }
        } else {
            // The PTY is not the child's controlling terminal. Signal only this CLI.
            assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGINT) }, 0);
            sent = Some(Instant::now());
        }
        None
    });
    assert!(
        sent.is_some() && stalled.is_none(),
        "SIGINT stalled, concurrent retry: {stalled:?}, {text}"
    );
    assert_eq!(status.signal(), Some(libc::SIGINT), "{text}");
    assert!(text.contains("legacy project identity settings"), "{text}");
    assert!(!log.exists() && !owner.join("key").exists());
    let retry = run(false).output().unwrap();
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(fs::read_to_string(log).unwrap(), "gpg\ntarget\n");
    assert!(!owner.join("key").exists());
}

#[cfg(unix)]
#[test]
fn f14_workspace_without_with_rechecks_caller_after_one_prompt() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::with_cached_version();
    let caller = f.0.join("sub");
    fs::create_dir(&caller).unwrap();
    let project = caller.join("shine.config.toml");
    let owner = f.0.join("shine.config.toml");
    let key = f.0.join("state/user.key");
    fs::write(&key, "user").unwrap();
    fs::write(
        f.0.join("state/config.toml"),
        format!(
            "schema_version=3\nage_identity={}\n",
            toml::Value::try_from(&key).unwrap()
        ),
    )
    .unwrap();
    fs::write(
        f.0.join("shine.workspace.toml"),
        "version=2\n[env]\ndefault_mode='dev'\nfiles=['one.toml','two.toml']\n",
    )
    .unwrap();
    for name in ["one.toml", "two.toml"] {
        fs::write(
            f.0.join(name),
            "version=1\n[secret]\nKEY=true\n[payload]\ndata='age:YQ=='\n",
        )
        .unwrap();
    }
    let log = f.0.join("calls");
    let age = f.0.join("tmp/age");
    fs::write(
        &age,
        r#"#!/bin/sh
echo "$1" >> "$LOG"
if [ "$1" = --version ]; then echo v1.3.0; exit; fi
[ "$1" = -d ] && [ "$2" = -i ] && [ "$3" = "$SHINE_CONFIG_DIR/user.key" ] || exit 1
printf 'version=1\n[values]\nKEY="synthetic"\n'
"#,
    )
    .unwrap();
    fs::set_permissions(&age, fs::Permissions::from_mode(0o700)).unwrap();
    for case in ["deny", "edit", "nearer", "approve"] {
        if case == "nearer" {
            fs::remove_file(&project).unwrap();
            fs::write(&owner, "age_identities=[]").unwrap();
        } else {
            fs::write(&project, "age_identities=[]").unwrap();
        }
        let mut cmd = f.command();
        cmd.current_dir(&caller)
            .env_remove("KEY")
            .env("LOG", &log)
            .env("PATH", f.0.join("tmp"))
            .args([
                "env",
                "run",
                "--",
                "/bin/sh",
                "-c",
                "test \"$KEY\" = synthetic",
            ]);
        let mut answered = false;
        let (status, text, _) = run_terminal_review(cmd, false, |text| {
            if answered || !text.contains("Use these identities") {
                return None;
            }
            answered = true;
            assert!(!log.exists());
            match case {
                "deny" => return Some(b"no\n"),
                "edit" | "nearer" => fs::write(&project, "[env]").unwrap(),
                _ => (),
            }
            Some(b"yes\n")
        });
        assert_eq!(
            text.matches("Use these identities").count(),
            1,
            "{case}: {text}"
        );
        assert_eq!(status.success(), case == "approve", "{case}: {text}");
        match case {
            "nearer" => {
                assert!(
                    text.contains("project changed during identity confirmation"),
                    "{text}"
                );
                fs::remove_file(&owner).unwrap();
            }
            "edit" => assert!(
                text.contains("calling project changed during identity confirmation"),
                "{text}"
            ),
            "approve" => assert_eq!(
                fs::read_to_string(&log)
                    .unwrap()
                    .lines()
                    .filter(|s| *s == "-d")
                    .count(),
                2
            ),
            _ => assert!(text.contains("confirmation cancelled"), "{text}"),
        }
        assert_eq!(log.exists(), case == "approve");
    }
}

#[test]
fn f09_workspace_alias_reviews_the_nearest_real_owner_before_explicit_decryption() {
    let f = Fixture::with_cached_version();
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=3\n[env]\nTOKEN_SECRET='age:YQ=='\n",
    )
    .unwrap();
    let nested = f.0.join("owner").join("nested");
    let caller = f.0.join("caller");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&caller).unwrap();
    mirror_directory_link(&nested, &caller.join("alias"));
    fs::write(f.0.join("owner/shine.config.toml"), "age_identity='old'").unwrap();
    fs::write(
        nested.join("custom.toml"),
        "version=2\n[env]\ndefault_mode='dev'\nfiles=['values.toml']\n",
    )
    .unwrap();
    fs::write(
        nested.join("values.toml"),
        "version=1\n[plain]\nPUBLIC='ok'\n",
    )
    .unwrap();
    let command = || {
        let mut cmd = f.command();
        cmd.current_dir(&caller).env("PATH", f.0.join("tmp")).args([
            "env",
            "run",
            "--workspace",
            "alias/custom.toml",
            "--with",
            "TOKEN",
            "--",
            "never-run",
        ]);
        cmd
    };
    let out = command().output().unwrap();
    assert_failed_with(&out, "legacy project identity settings");
    // Both initially absent project files must be rediscovered after the one prompt.
    #[cfg(unix)]
    for dir in [&caller, &nested] {
        let file = dir.join("shine.config.toml");
        let mut answered = false;
        let (status, text, _) = run_terminal_review(command(), false, |text| {
            if !answered && text.contains("Use these identities") {
                answered = true;
                fs::write(&file, "[env]\n").unwrap();
                return Some(b"yes\n");
            }
            None
        });
        assert!(
            answered
                && !status.success()
                && text.contains("project changed during identity confirmation"),
            "{text}"
        );
        fs::remove_file(file).unwrap();
    }
    fs::create_dir(nested.join("shine.config.toml")).unwrap();
    let out = command().output().unwrap();
    assert_failed_with(&out, "must be a regular file");
}

#[test]
fn mirror_registries_reject_before_any_lock_and_allow_readers() {
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    let tasks = "[tasks.keep]\ncommand = ['echo', 'kept']\n";
    fs::write(state.join("tasks.toml"), tasks).unwrap();
    mirror_directory_link(&f.0, &mirror);
    let mut failures = Vec::new();
    for args in [
        &["task", "save", "demo", "--", "echo", "hello"][..],
        &["task", "delete", "keep"],
        &["trust", "revoke", "preset"],
        &["env", "broker", "policy", "remove", "absent"],
    ] {
        let out = f.run_no_color(args);
        if out.status.success() || !String::from_utf8_lossy(&out.stderr).contains("managed mirrors")
        {
            failures.push(format!("{args:?} {out:?}"));
        }
    }
    for args in [
        &["task", "list"][..],
        &["trust", "list"],
        &["env", "broker", "policy", "list"],
    ] {
        f.run_expect_code(args, 0);
    }
    #[cfg(windows)]
    fs::remove_dir(&mirror).unwrap();
    #[cfg(unix)]
    fs::remove_file(&mirror).unwrap();
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(fs::read_to_string(state.join("tasks.toml")).unwrap(), tasks);
    for name in ["tasks.lock", "trust.lock", "ssh-secret-broker.lock"] {
        assert!(!state.join(name).exists(), "{name}");
    }
    f.run_expect_code(&["task", "delete", "keep"], 0);
}

#[cfg(windows)]
#[test]
fn mirror_ssh_refuses_redirected_session_before_listener_or_command() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    fs::create_dir_all(&mirror).unwrap();
    mirror_directory_link(&mirror, &state.join("run"));
    let out = f
        .command()
        .env("PATH", f.0.join("tmp"))
        .args(["ssh", "fixture.invalid"])
        .output()
        .unwrap();
    assert_failed_with(&out, "managed mirrors");
    assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn mirror_decryption_rejects_redirected_windows_temp_before_backend() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    fs::create_dir_all(&mirror).unwrap();
    let alias = f.0.join("alias");
    mirror_directory_link(&mirror, &alias);
    fs::write(
        state.join("config.toml"),
        "schema_version=3\n[env]\nGPG='dGVzdA=='\n",
    )
    .unwrap();
    let out = f
        .command()
        .env("PATH", f.0.join("tmp"))
        .env("TMP", &alias)
        .env("TEMP", &alias)
        .args(["env", "secret", "decrypt", "GPG"])
        .output()
        .unwrap();
    assert_failed_with(&out, "managed mirrors");
    assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn mirror_decryption_rejects_redirected_tmp_before_backend_and_cleans_safe_files() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    let tools = f.0.join("tools");
    fs::create_dir_all(&mirror).unwrap();
    fs::create_dir(&tools).unwrap();
    let alias = f.0.join("alias");
    mirror_directory_link(&mirror, &alias);
    fs::write(
        state.join("config.toml"),
        format!(
            "schema_version=3\nage_identity={}\n[env]\nGPG='dGVzdA=='\nAGE='age:dGVzdA=='\n",
            toml::Value::try_from(f.0.join("id")).unwrap()
        ),
    )
    .unwrap();
    fs::write(f.0.join("id"), "# synthetic\n").unwrap();
    let marker = f.0.join("called");
    for tool in ["age", "gpg"] {
        let path = tools.join(tool);
        fs::write(&path,"#!/bin/sh\necho called > \"$MARKER\"\nif [ \"$1\" = --version ]; then echo v1.3.0; exit; fi\nfor last do :; done\n[ -s \"$last\" ] || exit 4\nprintf ok\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |tmp: &std::path::Path, key: &str| {
        f.command()
            .env("PATH", &tools)
            .env("MARKER", &marker)
            .env("TMPDIR", tmp)
            .args(["env", "secret", "decrypt", key])
            .output()
            .unwrap()
    };
    for key in ["AGE", "GPG"] {
        let out = run(&alias, key);
        assert_failed_with(&out, "managed mirrors");
        assert!(!marker.exists());
        assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
    }
    let tmp = f.0.join("tmp");
    let out = run(&tmp, "GPG");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"ok");
    assert_eq!(fs::read_dir(tmp).unwrap().count(), 0);
}

#[test]
fn self_mirror_install_rejects_before_initialization_or_lock() {
    let f = Fixture::new();
    let state = f.0.join("state");
    for path in [
        "overlay/bin/shine",
        "overlay.shine-clone-tmp/program",
        ".shine-overlay-clone-test/bin/shine",
    ] {
        let out = f
            .command()
            .args(["self", "install", "--dest"])
            .arg(state.join(path))
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_stderr_contains(&out, "managed mirrors");
        assert!(!state.exists());
    }
    let mirror = state.join("overlay").join("sub");
    fs::create_dir_all(&mirror).unwrap();
    let alias = f.0.join("bin");
    mirror_directory_link(&mirror, &alias);
    let out = f
        .command()
        .args(["self", "install", "--dest"])
        .arg(alias.join("missing/../shine"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(fs::read_dir(mirror).unwrap().count(), 0);
    assert_eq!(fs::read_dir(state).unwrap().count(), 1);
}

#[test]
fn self_mirror_upgrade_rejects_sync_and_running_paths_before_discovery() {
    let (f, state) = Fixture::with_empty_state();
    let config = state.join("config.toml");
    let cache = state.join("update-check.json");
    fs::write(&cache, b"keep").unwrap();
    let contents = "schema_version=3\nself_install_dest='overlay/second/shine'\n";
    fs::write(&config, contents).unwrap();
    let run = |mut cmd: Command| {
        let out = cmd
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env("NO_PROXY", "")
            .args(["self", "upgrade"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_stderr_contains(&out, "managed mirrors");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("Checking for"));
        assert!(!state.join("self-install.lock").exists());
        assert_eq!(fs::read(&cache).unwrap(), b"keep");
    };
    run(f.command());
    assert_eq!(fs::read_to_string(&config).unwrap(), contents);
    assert!(!state.join("overlay").exists());
    fs::remove_file(&config).unwrap();
    let bin = state
        .join("overlay/bin")
        .join(if cfg!(windows) { "shine.exe" } else { "shine" });
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_shine"), &bin).unwrap();
    run(f.configure(Command::new(&bin)));
    assert!(!config.exists());
    assert_eq!(fs::read_dir(bin.parent().unwrap()).unwrap().count(), 1);
}

#[cfg(unix)]
fn install_mirrored_program(f: &Fixture) -> (PathBuf, impl Fn(&str) -> Output + '_) {
    let tools = uninstall_manager_path(f);
    let copy = f.0.join("bin/shine");
    let run = move |args: &[&str]| {
        f.command()
            .env_remove("SUDO_USER")
            .env("PATH", &tools)
            .args(args)
            .output()
            .unwrap()
    };
    let install = run(&["self", "install", "--dest", copy.to_str().unwrap()]);
    assert!(install.status.success(), "{install:?}");
    std::os::unix::fs::symlink(copy.parent().unwrap(), f.0.join("state/overlay")).unwrap();
    (copy, move |flag| run(&["self", "uninstall", flag]))
}

#[cfg(unix)]
#[test]
fn self_mirror_uninstall_protects_a_previously_owned_program() {
    let f = Fixture::new();
    let (copy, uninstall) = install_mirrored_program(&f);
    let state = f.0.join("state");
    let receipt = fs::read(state.join("self-installed.json")).unwrap();
    let config = fs::read(state.join("config.toml")).unwrap();
    let out = uninstall("--yes");
    assert!(!out.status.success(), "{out:?}");
    assert_stderr_contains(&out, "managed mirrors");
    assert!(copy.is_file());
    assert_eq!(
        fs::read(state.join("self-installed.json")).unwrap(),
        receipt
    );
    assert_eq!(fs::read(state.join("config.toml")).unwrap(), config);
    assert!(!state.join("app-lifecycle.lock").exists());
    let dry = uninstall("--dry-run");
    assert!(dry.status.success(), "{dry:?}");
    assert!(String::from_utf8_lossy(&dry.stdout).contains("Cleanup blocked"));
    assert!(copy.exists());
    fs::remove_file(state.join("overlay")).unwrap();
    let out = uninstall("--yes");
    assert!(out.status.success(), "{out:?}");
    assert!(!copy.exists());
}

#[cfg(unix)]
#[test]
fn self_mirror_uninstall_can_retire_an_absent_program_without_touching_the_mirror() {
    let f = Fixture::new();
    let (copy, uninstall) = install_mirrored_program(&f);
    let state = f.0.join("state");
    fs::remove_file(&copy).unwrap();
    let out = uninstall("--yes");
    assert!(out.status.success(), "{out:?}");
    assert!(!state.join("self-installed.json").exists());
    assert!(state.join("overlay").is_symlink());
    assert_eq!(fs::read_dir(copy.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn self_install_failure_notices_encode_paths_and_preserve_refusal_and_cleanup() {
    let (fixture, state) = Fixture::with_empty_state();
    let config = "schema_version=3\n";
    fs::write(state.join("config.toml"), config).unwrap();
    let root = fixture.0.join(if cfg!(unix) {
        "install\nFORGED\r\t\u{1b}"
    } else {
        "install中文"
    });
    fs::create_dir(&root).unwrap();
    let blocked = root.join("parent-file");
    fs::write(&blocked, "retain").unwrap();
    let directory = root.join("occupied-directory");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("keep"), "retain").unwrap();
    for dest in [blocked.join("shine"), directory.clone()] {
        let output = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["self", "install", "--dest"])
            .arg(&dest)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(
            text.contains("failed to copy to") && text.contains("Caused by:"),
            "{text}"
        );
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!text.contains("\nFORGED"));
        assert_eq!(fs::read_to_string(&blocked).unwrap(), "retain");
        assert_eq!(
            fs::read_to_string(directory.join("keep")).unwrap(),
            "retain"
        );
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            2,
            "staged binary leaked"
        );
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
    }
    let binary = root.join(if cfg!(windows) { "shine.exe" } else { "shine" });
    fs::copy(env!("CARGO_BIN_EXE_shine"), &binary).unwrap();
    let before = shine_core::digest::sha256_hex(&fs::read(&binary).unwrap());
    let output = fixture
        .configure(Command::new(&binary))
        .env("NO_COLOR", "1")
        .args(["self", "install", "--dest"])
        .arg(&binary)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("source and destination are the same binary"));
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(!text.contains("\nFORGED"));
    assert_eq!(
        shine_core::digest::sha256_hex(&fs::read(&binary).unwrap()),
        before
    );
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
}

#[test]
fn preset_failures_escape_operands_and_preserve_source_configuration() {
    let (fixture, state) = Fixture::with_empty_state();
    let config = "schema_version=3\n";
    fs::write(state.join("config.toml"), config).unwrap();
    let missing = fixture.0.join(if cfg!(unix) {
        "missing\nFORGED\r\t\u{1b}"
    } else {
        "missing中文"
    });
    let file = fixture.0.join(if cfg!(unix) {
        "file\nFORGED\r\t\u{1b}"
    } else {
        "file中文"
    });
    fs::write(&file, "retain").unwrap();
    for prefix in [vec!["preset", "link"], vec!["preset", "overlay", "link"]] {
        for (path, create) in [(&missing, false), (&file, false), (&file, true)] {
            let mut command = fixture.command();
            command.env("NO_COLOR", "1").args(&prefix).arg(path);
            if create {
                command.arg("--create");
            }
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            let text = String::from_utf8(output.stderr).unwrap();
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(!text.contains("\nFORGED"), "{text:?}");
            assert_eq!(
                fs::read_to_string(state.join("config.toml")).unwrap(),
                config
            );
            assert_eq!(fs::read_to_string(&file).unwrap(), "retain");
            assert!(!missing.exists());
        }
    }
    let output = fixture.run_expect_code(&["preset", "copy", "app/missing\nFORGED\r\t\u{1b}"], 1);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "Error: built-in preset not found: app/missing\\nFORGED\\r\\t\\u{1b}\n"
    );
    assert!(!fixture.0.join("app").exists());
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
}

#[test]
fn preset_extraction_checks_destination_types_before_writing() {
    let fixture = Fixture::new();
    let category = fixture.0.join("app/git");
    fs::create_dir_all(category.join("shine.toml")).unwrap();
    let gitconfig = category.join("gitconfig");
    fs::write(&gitconfig, b"local changes").unwrap();
    let copy = fixture.run_expect_code(&["preset", "copy", "app/git", "--force"], 1);
    assert_stderr_contains(&copy, "shine.toml");
    assert_eq!(fs::read(&gitconfig).unwrap(), b"local changes");

    let out = fixture.0.join("export");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("sys"), b"existing file").unwrap();
    let export = fixture.run_expect_code(&["preset", "export", "export"], 1);
    assert_stderr_contains(&export, "sys");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    assert_eq!(fs::read(out.join("sys")).unwrap(), b"existing file");
}

#[cfg(unix)]
#[test]
fn preset_export_uses_overlay_executable_intent_for_new_files() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let overlay = fixture.0.join("overlay");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&overlay).unwrap();
    fs::write(
        state.join("config.toml"),
        format!(
            "schema_version = 3\npresets_overlay_dir = {}\n",
            toml::Value::String(overlay.to_string_lossy().into_owned())
        ),
    )
    .unwrap();
    for (name, mode) in [("helper", 0o755), ("library.sh", 0o644)] {
        let path = overlay.join(name);
        fs::write(&path, name).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    fixture.run_expect_code(&["preset", "export", "out"], 0);
    let out = fixture.0.join("out");
    for (name, executable) in [("helper", true), ("library.sh", false)] {
        let path = out.join(name);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0,
            executable,
            "{name}"
        );
        assert_eq!(fs::read_to_string(path).unwrap(), name);
    }
    let existing = out.join("helper");
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o640)).unwrap();
    fixture.run_expect_code(&["preset", "export", "out", "--force"], 0);
    assert_eq!(
        fs::metadata(existing).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(
        fs::metadata(out.join("library.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0o111
    );
}

#[test]
fn preset_copy_encodes_destination_preserving_existing_files_and_config() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let work = fixture.0.join(if cfg!(unix) {
        "copy\nFORGED=copy\r\t\u{1b}\\literal中文"
    } else {
        "copy中文"
    });
    fs::create_dir(&work).unwrap();
    for existing in [false, true] {
        let output = fixture
            .command()
            .current_dir(&work)
            .env("NO_COLOR", "1")
            .args(["preset", "copy", "shell/proxy"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("file(s)"), "{text}");
        assert!(
            text.contains(if existing {
                "files skipped"
            } else {
                "files created"
            }),
            "{text}"
        );
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        let header = text.lines().next().unwrap();
        assert!(
            header.starts_with("Copying built-in preset shell/proxy to "),
            "{text:?}"
        );
        assert!(header.ends_with(" ..."), "{text:?}");
        if cfg!(unix) {
            assert!(
                header.contains("copy\\nFORGED=copy\\r\\t\\u{1b}\\literal中文"),
                "{text:?}"
            );
        }
        let path = work.join("shell/proxy/shine.toml");
        if existing {
            assert_eq!(fs::read(path).unwrap(), b"unrelated user content\n");
            assert!(
                text.contains("skipped (already exist; use --force to overwrite)"),
                "{text:?}"
            );
        } else {
            assert!(path.is_file());
            fs::write(path, b"unrelated user content\n").unwrap();
        }
    }
    assert_eq!(
        fs::read(state.join("config.toml")).unwrap(),
        b"schema_version = 3\n"
    );
}

#[test]
fn preset_activation_hints_use_templates_and_separate_escaped_paths() {
    let fixture = Fixture::new();
    // Apostrophes and shell metacharacters remain legal on Windows too.
    let destination = fixture.0.join("custom presets 'quoted' $NAME");
    fs::create_dir_all(&destination).unwrap();
    let output = fixture.run_in(&destination, &["preset", "copy", "shell/proxy"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("`shine preset overlay link <PATH>`"),
        "{output:?}"
    );
    let shown = stdout
        .lines()
        .find_map(|line| line.strip_prefix("  PATH (display-escaped): "))
        .unwrap();
    let shown: String = serde_json::from_str(shown).unwrap();
    assert_eq!(
        fs::canonicalize(shown).unwrap(),
        fs::canonicalize(&destination).unwrap()
    );
    assert!(!stdout.contains("Tip: run `"), "{output:?}");
    // Without the explicit config-dir override, export emits the activation hint.
    let output = fixture
        .command()
        .env_remove("SHINE_CONFIG_DIR")
        .args(["preset", "export"])
        .arg(&destination)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("`shine preset link <PATH>`"), "{output:?}");
    assert!(
        stdout.contains(&format!(
            "PATH (display-escaped): {:?}",
            destination.to_string_lossy()
        )),
        "{output:?}"
    );
    assert!(!stdout.contains("Tip: run `"), "{output:?}");
}

#[test]
fn task_run_help_describes_saved_and_caller_working_directories() {
    let fixture = Fixture::new();
    for args in [vec!["task", "--help"], vec!["task", "run", "--help"]] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(help.contains("Run a saved task in its saved working directory, or the caller's directory if none was saved"), "{args:?}: {help}");
        assert!(
            !help.contains("Run a saved task in the current directory"),
            "{args:?}: {help}"
        );
    }
    assert!(!fixture.0.join("state").exists());
}

#[tokio::test]
async fn sys_status_reports_per_item_records_without_mutating_them() {
    let (fixture, state) = Fixture::with_empty_state();
    let os = cli::sys::detect_os_id().await.unwrap();
    let mut manifest = shine_core::runtime::SysRunManifest::default();
    for (index, (label, managed, status)) in [
        (
            "ASCII",
            false,
            shine_core::runtime::SysItemStatus::Installed,
        ),
        (
            "中文标签中文标签",
            true,
            shine_core::runtime::SysItemStatus::Updated,
        ),
        (
            "e\u{301}",
            false,
            shine_core::runtime::SysItemStatus::Failed,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        manifest.entries.push(shine_core::runtime::SysRunEntry {
            os_id: os.clone(),
            item_id: format!("item-{index}"),
            label: label.into(),
            status,
            detail: "recorded detail".into(),
            updated_at: index.to_string(),
            managed,
            profile_enabled: false,
            receipt: None,
        });
    }
    let mut foreign = manifest.entries[0].clone();
    foreign.os_id = "foreign-os".into();
    foreign.label = "Foreign item".into();
    manifest.entries.push(foreign.clone());
    // Foreign-only and genuinely empty records share the current-OS empty state.
    for entries in [manifest.entries.clone(), vec![foreign], vec![]] {
        manifest.entries = entries;
        let bytes = toml::to_string(&manifest).unwrap();
        let path = state.join("sys-manifest.toml");
        fs::write(&path, &bytes).unwrap();
        let output = fixture.run_expect_code(&["sys", "list"], 0);
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains("Foreign item"), "{stdout}");
        assert!(!stdout.contains("bootstrap"), "{stdout}");
        assert!(stdout.contains("INSTALLED") && stdout.contains("ENABLED"));
        for label in ["ASCII", "中文标签中文标签", "e\u{301}"] {
            assert_eq!(stdout.contains(label), manifest.entries.len() > 1);
        }
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn self_install_path_hint_preserves_literal_directory_and_existing_path() {
    let fixture = Fixture::new();
    let dir = fixture
        .0
        .join("space ' \" $HOME $(touch sentinel) `touch sentinel` \\ 中文");
    let dest = dir.join("shine");
    let output = fixture
        .command()
        .env("NO_COLOR", "1")
        .args(["self", "install", "--dest"])
        .arg(&dest)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(dest.is_file());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let command = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Add it to PATH, for example: "))
        .unwrap();
    let output = Command::new("/bin/sh")
        .current_dir(&fixture.0)
        .env("PATH", "/usr/bin:/bin")
        .arg("-c")
        .arg(format!("{command}; printf '%s' \"$PATH\""))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}:/usr/bin:/bin", dir.display())
    );
    assert!(!fixture.0.join("sentinel").exists());
    let config: toml::Value =
        toml::from_str(&fs::read_to_string(fixture.0.join("state/config.toml")).unwrap()).unwrap();
    assert_eq!(
        config["self_install_dest"].as_str(),
        Some(dest.to_str().unwrap())
    );
}

#[test]
fn migration_preview_encodes_diff_without_changing_applied_metadata() {
    let fixture = Fixture::new();
    let category = if cfg!(unix) {
        "demo\nFORGED\r\t\u{1b}"
    } else {
        "demo中文"
    };
    let root = fixture.0.join("presets");
    let app = root.join("app").join(category);
    fs::create_dir_all(&app).unwrap();
    let original = format!(
        "# preserved\tcomment\r\ndest = '~/.demo'\r\npost_install = {{ command = 'shine', args = ['app', 'artifact', 'apply', {}] }}\r\n[artifact]\r\nscript = 'build.ts'\r\n",
        serde_json::to_string(category).unwrap()
    );
    fs::write(app.join("shine.toml"), &original).unwrap();
    fs::write(
        app.join("build.ts"),
        "throw new Error('must not execute');\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["preset", "migrate"])
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    let json = run(&["--dry-run", "--format", "json"]);
    assert!(json.status.success(), "{json:?}");
    assert!(json.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        report["files"][0]["target"],
        format!("app/{category}/shine.toml")
    );
    let preview = run(&["--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(preview.stderr.is_empty());
    assert_eq!(
        fs::read(app.join("shine.toml")).unwrap(),
        original.as_bytes()
    );
    assert!(!fixture.0.join("state").exists());
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(!text.contains("\nFORGED"), "{text:?}");
    assert!(text.contains(r"# preserved\tcomment"), "{text:?}");
    assert!(!text.contains(r"comment\r"), "{text:?}");
    assert!(text.contains("Line endings: CRLF (displayed as LF)."));
    assert!(text.contains(" # preserved\\tcomment\n"), "{text:?}");
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("--- a/"))
            .count(),
        1
    );
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("+++ b/"))
            .count(),
        1
    );
    let applied = run(&["--yes", "--format", "json"]);
    assert!(applied.status.success(), "{applied:?}");
    let applied_report: serde_json::Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(applied_report["status"], "applied");
    let bytes = fs::read(app.join("shine.toml")).unwrap();
    assert_eq!(
        shine_core::digest::sha256_hex(&bytes),
        report["files"][0]["candidate_sha256"]
    );
    assert!(
        bytes
            .windows(b"# preserved\tcomment\r\n".len())
            .any(|w| w == b"# preserved\tcomment\r\n")
    );
    assert_eq!(
        fs::read_to_string(app.join("build.ts")).unwrap(),
        "throw new Error('must not execute');\n"
    );
}

#[cfg(unix)]
#[test]
fn blocked_plan_and_development_notice_encode_targets_without_executing() {
    let fixture = Fixture::new();
    let category = "demo\nFORGED\r\t\u{1b}";
    let target = format!("app/{category}");
    let app = fixture.0.join("state/presets/app").join(category);
    fs::create_dir_all(&app).unwrap();
    fs::write(
        fixture.0.join("state/config.toml"),
        "schema_version=3\n[env]\nENABLE='1'\n",
    )
    .unwrap();
    fs::write(app.join("shine.toml"), "metadata_schema_version=2\ndest='~/.demo'\n[permissions]\nschema_version=2\nopaque_code='unrestricted'\n[[files]]\nsource='config.txt'\ngenerator={script='generate.ts', runtime='bun', env=[{ source='ENABLE', sensitivity='plain' }], when_env='ENABLE'}\n").unwrap();
    fs::write(app.join("config.txt"), "original\n").unwrap();
    let sentinel = fixture.0.join("must-not-run");
    fs::write(
        app.join("generate.ts"),
        format!(
            "await Bun.write({:?}, 'ran');\n",
            sentinel.to_str().unwrap()
        ),
    )
    .unwrap();
    for trusted in [false, true] {
        if trusted {
            let grant = fixture.run(&["trust", "grant", &target, "--development", "--yes"]);
            assert!(grant.status.success(), "{grant:?}");
        }
        let output = fixture.run_expect_code(&["app", "install", category, "--yes"], 1);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("security Plan is blocked; no changes were made"));
        assert!(
            stderr.contains("code analysis blocked this operation"),
            "{stderr}"
        );
        assert!(!sentinel.exists());
        assert!(!fixture.0.join("state/app-manifest.toml").exists());
        assert!(!fixture.0.join("home/.demo/config.txt").exists());
        for text in [&stdout, &stderr] {
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(!text.contains("\nFORGED"), "{text:?}");
        }
        if trusted {
            assert!(stdout.contains(r"app/demo\nFORGED\r\t\u{1b} · code changes allowed"));
        } else {
            assert!(
                stderr.contains("original target (control characters; copyable command omitted)")
            );
            assert!(!stderr.contains("`shine trust inspect"));
        }
    }
}

#[test]
fn preset_migration_artifact_hint_preserves_category_argument() {
    for (category, posix, powershell) in [
        ("demo", "demo", "demo"),
        ("demo space", "'demo space'", "'demo space'"),
        ("it's", "'it'\\''s'", "'it''s'"),
        ("literal$HOME", "'literal$HOME'", "'literal$HOME'"),
        #[cfg(unix)]
        ("double\"quote", "'double\"quote'", ""),
    ] {
        let fixture = Fixture::new();
        let root = fixture.0.join("presets");
        let app = root.join("app").join(category);
        fs::create_dir_all(&app).unwrap();
        let quoted = toml::Value::String(category.into()).to_string();
        let original = format!(
            "dest = '~/.demo'\npost_install = {{ command = 'shine', args = ['app', 'artifact', 'apply', {quoted}] }}\n[artifact]\nscript = 'build.ts'\n"
        );
        fs::write(app.join("shine.toml"), &original).unwrap();
        let script = "throw new Error('artifact must not run during migration');\n";
        fs::write(app.join("build.ts"), script).unwrap();
        let output = fixture
            .command()
            .env("NO_COLOR", "1")
            .args(["preset", "migrate"])
            .arg(&root)
            .arg("--dry-run")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let command = stdout
            .lines()
            .find_map(|line| line.strip_prefix("    Next: run `"))
            .and_then(|line| line.strip_suffix("` after relevant changes."))
            .unwrap();
        let expected = if cfg!(windows) { powershell } else { posix };
        assert_eq!(command, format!("shine app artifact apply {expected}"));
        #[cfg(unix)]
        {
            // Parse only: set positional arguments instead of executing the suggested operation.
            let parsed = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("set -- {command}; printf '%s\\0' \"$@\""))
                .env("HOME", fixture.0.join("home"))
                .output()
                .unwrap();
            assert!(parsed.status.success(), "{parsed:?}");
            assert!(parsed.stderr.is_empty(), "{parsed:?}");
            assert_eq!(
                parsed.stdout,
                format!("shine\0app\0artifact\0apply\0{category}\0").as_bytes()
            );
        }
        #[cfg(windows)]
        {
            // A local function captures arguments; no artifact command is invoked.
            let parsed = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(format!(
                    "function shine {{ ConvertTo-Json -Compress -InputObject @($args) }}; {command}"
                ))
                .output()
                .unwrap();
            assert!(parsed.status.success(), "{parsed:?}");
            assert!(parsed.stderr.is_empty(), "{parsed:?}");
            let args: Vec<String> = serde_json::from_slice(&parsed.stdout).unwrap();
            assert_eq!(args, ["app", "artifact", "apply", category]);
        }
        assert_eq!(
            fs::read_to_string(app.join("shine.toml")).unwrap(),
            original
        );
        assert_eq!(fs::read_to_string(app.join("build.ts")).unwrap(), script);
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn dotenv_export_preview_counts_only_effective_non_secret_values() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("shine.workspace.toml");
    let base = fixture.0.join("base.toml");
    let overlay = fixture.0.join("production.toml");
    let workspace_text = "version = 2\n[env]\nfiles = ['base.toml', 'production.toml']\n";
    let base_text = "version = 1\n[plain]\nPUBLIC = 'public-value-sentinel'\nSHADOWED = 'shadowed-value-sentinel'\n[secret]\nTOKEN = 'secret-value-sentinel'\n";
    let overlay_text = "version = 1\n[secret]\nSHADOWED = true\n";
    fs::write(&workspace, workspace_text).unwrap();
    fs::write(&base, base_text).unwrap();
    fs::write(&overlay, overlay_text).unwrap();
    // Pending/unsealed secrets would fail if preview tried the secret export path.
    for include_secrets in [false, true] {
        for existing in [false, true] {
            let destination = fixture.0.join("export.env");
            if existing {
                fs::write(&destination, "existing-output-sentinel").unwrap();
            }
            let mut command = fixture.command();
            command
                .env("NO_COLOR", "1")
                .args([
                    "env",
                    "workspace",
                    "export",
                    "--format",
                    "dotenv",
                    "--mode",
                    "production",
                    "--dry-run",
                    "--output",
                ])
                .arg(&destination);
            if include_secrets {
                command.arg("--include-secrets");
            }
            if existing {
                command.arg("--force");
            }
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            let suffix = if include_secrets {
                "; --include-secrets will be applied during actual export."
            } else {
                "."
            };
            assert_eq!(
                stdout.trim(),
                format!(
                    "Would export 1 non-secret variable(s) for mode production to {:?}. Secrets were not decrypted or counted{suffix}",
                    destination.to_string_lossy()
                )
            );
            for sentinel in [
                "public-value-sentinel",
                "shadowed-value-sentinel",
                "secret-value-sentinel",
                "existing-output-sentinel",
            ] {
                assert!(!stdout.contains(sentinel), "{stdout}");
            }
            if existing {
                assert_eq!(
                    fs::read_to_string(&destination).unwrap(),
                    "existing-output-sentinel"
                );
                fs::remove_file(&destination).unwrap();
            } else {
                assert!(!destination.exists());
            }
            for (path, original) in [
                (&workspace, workspace_text),
                (&base, base_text),
                (&overlay, overlay_text),
            ] {
                assert_eq!(fs::read_to_string(path).unwrap(), original);
            }
        }
    }
}

#[test]
fn broker_file_policy_updates_pin_the_host_and_review_the_changed_binding() {
    use base64::Engine;
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.workspace.toml"),
        "version=3\n[env]\ndefault_mode='dev'\n[[file_groups.keys.files]]\nsource='key.enc'\ntarget='private/key'\n"
    ).unwrap();
    let ciphertext = |value: &str| {
        let bytes = format!("age-encryption.org/v1\n{value}");
        let encoded = format!(
            "age:{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        fs::write(fixture.0.join("key.enc"), &encoded).unwrap();
        shine_core::digest::sha256_hex(encoded.as_bytes())
    };
    let run = |action: &str, target: &str, code| {
        fixture.run_expect_code(
            &[
                "env",
                "broker",
                "policy",
                action,
                "--name",
                "deploy",
                "--ssh-target",
                target,
                "--workspace",
                "shine.workspace.toml",
                "--remote-workspace",
                "/srv/shine.workspace.toml",
                "--file-group",
                "keys",
                "--mode",
                "dev",
                "--operation",
                "export",
                "--migrate-file-policy",
            ],
            code,
        )
    };
    let old = ciphertext("first");
    run("add", "dev-host", 0);
    let path = fixture.0.join("state/ssh-secret-broker.toml");
    let original = fs::read(&path).unwrap();
    run("add", "dev-host", 0);
    for action in ["add", "update"] {
        let out = run(action, "prod-host", 1);
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("dev-host") && error.contains("prod-host"),
            "{error}"
        );
    }
    let new = ciphertext("second");
    run("add", "dev-host", 1);
    let out = run("update", "dev-host", 1);
    let review = String::from_utf8(out.stderr).unwrap();
    for field in ["deploy", "SSH target: dev-host", &old, &new] {
        assert!(review.contains(field), "{review}");
    }
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn broker_policy_diffs_encode_controls_and_preserve_update_approval() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("shine.workspace.toml");
    fs::write(&workspace, "version = 2\n[env]\nfiles = ['env.toml']\n").unwrap();
    let source = fixture.0.join("env.toml");
    let source_bytes = "version = 1\n[secret]\nTOKEN = true\n[payload]\ndata = 'not-decrypted-by-policy-commands'\n";
    fs::write(&source, source_bytes).unwrap();
    let input = |operation: &str, argument: &str| {
        let mut command = fixture.command();
        command.args(["env", "broker", "policy", operation]);
        if operation == "diff" {
            command.arg("review");
        } else {
            command.args([
                "--name",
                "review",
                "--ssh-target",
                "example.invalid",
                "--project",
                "project\u{85}\u{9b}31m",
            ]);
        }
        command.arg("--workspace").arg(&workspace).args([
            "--mode",
            "dev",
            "--release",
            "TOKEN",
            "--",
            "echo",
            argument,
        ]);
        command
    };
    let added = input("add", "original").output().unwrap();
    assert!(added.status.success(), "{added:?}");
    let policy = fixture.0.join("state/ssh-secret-broker.toml");
    let original = fs::read(&policy).unwrap();
    // A workspace hash change puts the control-bearing project in both diffs.
    let workspace_bytes = "# changed\nversion = 2\n[env]\nfiles = ['env.toml']\n";
    fs::write(&workspace, workspace_bytes).unwrap();
    let mut modes = vec![
        (false, false, None),
        (false, true, None),
        (false, true, Some("FORCE_COLOR")),
        (false, true, Some("CLICOLOR_FORCE")),
    ];
    if cfg!(unix) {
        modes.extend([(true, false, None), (true, true, None)]);
    }
    for operation in ["diff", "update"] {
        for &(terminal_stdout, no_color, force_color) in &modes {
            let mut command = input(operation, "changed\targument");
            configure_color(&mut command, no_color, force_color);
            #[cfg(unix)]
            let (output, terminal) = if terminal_stdout {
                output_with_terminal(command, true)
            } else {
                (command.output().unwrap(), Vec::new())
            };
            #[cfg(not(unix))]
            let (output, terminal) = (command.output().unwrap(), Vec::new());
            let text = String::from_utf8_lossy(if terminal_stdout {
                &terminal
            } else {
                &output.stdout
            });
            assert_eq!(
                output.status.code(),
                Some(if operation == "diff" { 0 } else { 1 }),
                "{output:?}"
            );
            if operation == "update" {
                assert_stderr_contains(&output, "reading policy update confirmation");
            }
            assert!(text.contains("project\\u{85}\\u{9b}31m"), "{text:?}");
            assert!(!text.contains(['\u{85}', '\u{9b}', '\t']), "{text:?}");
            let colored = force_color.is_some() || (terminal_stdout && !no_color);
            assert_eq!(text.contains("\x1b["), colored, "{text:?}");
            if colored {
                for prefix in ["\x1b[36m@@ ", "\x1b[32m+", "\x1b[31m-"] {
                    assert!(text.contains(prefix), "{text:?}");
                }
            }
            assert_eq!(fs::read(&policy).unwrap(), original);
        }
    }
    assert_eq!(fs::read_to_string(&workspace).unwrap(), workspace_bytes);
    assert_eq!(fs::read_to_string(source).unwrap(), source_bytes);
    assert!(!fixture.0.join("state/trust.toml").exists());
}

#[test]
fn broker_duplicate_policy_hint_preserves_policy_and_update_approval() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("shine.workspace.toml");
    fs::write(&workspace, "version = 2\n[env]\nfiles = ['env.toml']\n").unwrap();
    fs::write(fixture.0.join("env.toml"), "version = 1\n[secret]\nTOKEN = true\n[payload]\ndata = 'not-decrypted-by-policy-commands'\n").unwrap();
    let run = |operation: &str, argument: &str| {
        fixture
            .command()
            .env("NO_COLOR", "1")
            .args([
                "env",
                "broker",
                "policy",
                operation,
                "--name",
                "review",
                "--ssh-target",
                "example.invalid",
                "--workspace",
            ])
            .arg(&workspace)
            .args([
                "--mode",
                "dev",
                "--release",
                "TOKEN",
                "--",
                "echo",
                argument,
            ])
            .output()
            .unwrap()
    };
    let added = run("add", "original");
    assert_eq!(added.status.code(), Some(0), "{added:?}");
    assert!(added.stderr.is_empty(), "{added:?}");
    assert!(
        String::from_utf8_lossy(&added.stdout).contains("added SSH secret broker policy review")
    );
    let policy = fixture.0.join("state/ssh-secret-broker.toml");
    let original = fs::read(&policy).unwrap();
    let duplicate = run("add", "changed");
    assert_eq!(duplicate.status.code(), Some(1), "{duplicate:?}");
    assert!(duplicate.stdout.is_empty(), "{duplicate:?}");
    let error = String::from_utf8_lossy(&duplicate.stderr);
    for fragment in [
        "policy review already exists",
        "shine env broker policy update --name review",
        "policy parameters supplied again",
        "--ssh-target",
        "--workspace",
        "--mode",
        "--release or --release-all-declared",
        "command after `--`",
        "--project",
        "--remote-workspace",
        "Review and confirmation are still required for changes",
        "shine env broker policy update --help",
    ] {
        assert!(error.contains(fragment), "{error}");
    }
    assert!(!error.contains("policy update review"), "{error}");
    assert_eq!(fs::read(&policy).unwrap(), original);
    let help = fixture.run(&["env", "broker", "policy", "update", "--help"]);
    assert_eq!(help.status.code(), Some(0), "{help:?}");
    assert!(help.stderr.is_empty(), "{help:?}");
    let help = String::from_utf8_lossy(&help.stdout);
    for option in [
        "--name",
        "--ssh-target",
        "--workspace",
        "--mode",
        "--release",
        "--release-all-declared",
        "--project",
        "--remote-workspace",
    ] {
        assert!(help.contains(option), "{help}");
    }
    // Supplying the corrected arguments does not approve a changed policy.
    let update = run("update", "changed");
    assert_eq!(update.status.code(), Some(1), "{update:?}");
    assert_stdout_contains(&update, "changed");
    assert_stderr_contains(&update, "reading policy update confirmation");
    assert_eq!(fs::read(&policy).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[test]
fn identity_generation_preserves_non_utf8_paths_and_replacement_boundaries() {
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
    for in_parent in [false, true] {
        for mode in ["create", "conflict", "force", "failed", "invalid"] {
            for alias_exists in [false, true] {
                let fixture = Fixture::new();
                let bin = fixture.0.join("test-bin");
                fs::create_dir(&bin).unwrap();
                let program = bin.join("age-keygen");
                // Only public placeholders; never invoke a real backend or hardware.
                fs::write(
                    &program,
                    r#"#!/bin/sh
[ "$1" = -o ] && [ "$#" = 2 ] || exit 92
printf '%s' "$2" > "$SHINE_TEST_ARGV"
[ "$SHINE_TEST_MODE" != failed ] || exit 7
set -C
if [ "$SHINE_TEST_MODE" = invalid ]; then
    printf 'no recipient\n' > "$2"
else
    printf '# recipient: age1reviewplaceholder\n' > "$2"
fi
"#,
                )
                .unwrap();
                fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
                let component = std::ffi::OsString::from_vec(b"identity-\xff".to_vec());
                let raw = if in_parent {
                    fixture.0.join(&component).join("identity.txt")
                } else {
                    fixture.0.join(&component)
                };
                let alias = PathBuf::from(raw.to_string_lossy().into_owned());
                fs::create_dir_all(raw.parent().unwrap()).unwrap();
                fs::create_dir_all(alias.parent().unwrap()).unwrap();
                if alias_exists {
                    fs::write(&alias, b"unrelated sibling").unwrap();
                }
                if mode != "create" {
                    fs::write(&raw, b"old identity").unwrap();
                }
                let log = fixture.0.join("argv");
                let mut command = fixture.command();
                command
                    .env("PATH", &bin)
                    .env("NO_COLOR", "1")
                    .env("SHINE_TEST_ARGV", &log)
                    .env("SHINE_TEST_MODE", mode)
                    .args(["env", "secret", "identity", "init", "--output"])
                    .arg(&raw);
                if matches!(mode, "force" | "failed" | "invalid") {
                    command.arg("--force");
                }
                let result = command.output().unwrap();
                let success = matches!(mode, "create" | "force");
                assert_eq!(
                    result.status.code(),
                    Some(if success { 0 } else { 1 }),
                    "parent={in_parent} mode={mode} alias={alias_exists}: {result:?}"
                );
                if success {
                    assert!(result.stderr.is_empty(), "{result:?}");
                    assert_eq!(
                        fs::read(&raw).unwrap(),
                        b"# recipient: age1reviewplaceholder\n"
                    );
                    assert_eq!(
                        fs::metadata(&raw).unwrap().permissions().mode() & 0o777,
                        0o600
                    );
                    let stdout = String::from_utf8(result.stdout).unwrap();
                    assert!(
                        stdout.contains("non-UTF-8; copyable age_identity assignment omitted"),
                        "{stdout}"
                    );
                    assert!(!stdout.contains("Set age_identity = "), "{stdout}");
                } else {
                    assert_eq!(fs::read(&raw).unwrap(), b"old identity");
                    let error = String::from_utf8_lossy(&result.stderr);
                    let expected = match mode {
                        "conflict" => "already exists; pass --force",
                        "failed" => "failed",
                        _ => "no recipient found",
                    };
                    assert!(error.contains(expected), "{error}");
                }
                if mode == "conflict" {
                    assert!(!log.exists(), "conflict must not invoke keygen");
                } else {
                    let generated =
                        PathBuf::from(std::ffi::OsString::from_vec(fs::read(log).unwrap()));
                    assert_ne!(generated, raw);
                    assert_eq!(
                        generated.parent().unwrap().parent().unwrap(),
                        raw.parent().unwrap()
                    );
                }
                if alias_exists {
                    assert_eq!(fs::read(&alias).unwrap(), b"unrelated sibling");
                } else {
                    assert!(!alias.exists());
                }
                for parent in [raw.parent().unwrap(), alias.parent().unwrap()] {
                    assert!(!fs::read_dir(parent).unwrap().any(|entry| {
                        entry
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".shine-identity-")
                    }));
                }
                assert!(!fixture.0.join("state/config.toml").exists());
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn identity_generation_passes_native_path_to_failing_backend() {
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
    for touch_id in [false, true] {
        if touch_id && !cfg!(target_os = "macos") {
            continue;
        }
        let fixture = Fixture::new();
        let bin = fixture.0.join("test-bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join(if touch_id {
            "age-plugin-se"
        } else {
            "age-keygen"
        });
        // A failing substitute records argv without requiring the filesystem to
        // support raw filename bytes (the local macOS filesystem rejects them).
        fs::write(&program, "#!/bin/sh\nfor arg do output=$arg; done\nprintf '%s' \"$output\" > \"$SHINE_TEST_ARGV\"\nexit 7\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let raw = fixture
            .0
            .join(std::ffi::OsString::from_vec(b"identity-\xff".to_vec()));
        let alias = PathBuf::from(raw.to_string_lossy().into_owned());
        fs::write(&alias, b"unrelated sibling").unwrap();
        let log = fixture.0.join("argv");
        let mut command = fixture.command();
        command
            .env("PATH", &bin)
            .env("SHINE_TEST_ARGV", &log)
            .args(["env", "secret", "identity", "init", "--output"])
            .arg(&raw);
        if touch_id {
            command.arg("--touch-id");
        }
        let result = command.output().unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert_stderr_contains(&result, "failed");
        let staged = PathBuf::from(std::ffi::OsString::from_vec(fs::read(log).unwrap()));
        assert_eq!(
            staged.parent().unwrap().parent().unwrap(),
            fixture.0.canonicalize().unwrap()
        );
        assert!(!staged.exists() && !raw.exists());
        assert_eq!(fs::read(alias).unwrap(), b"unrelated sibling");
        assert!(!fixture.0.join("state/config.toml").exists());
    }
}

#[test]
#[ignore = "requires real age-keygen to derive native recipients"]
fn identity_list_derives_every_native_recipient_independently_of_comments() {
    let (fixture, state) = Fixture::with_empty_state();
    let identity = fixture.0.join("native.txt");
    let keygen = |args: &[&str]| {
        let output = fixture
            .configure(Command::new("age-keygen"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "age-keygen failed");
        String::from_utf8(output.stdout).unwrap()
    };
    let first = keygen(&[]);
    let second = keygen(&[]);
    let config = format!(
        "schema_version=3\nage_identity={}\n",
        toml::Value::try_from(&identity).unwrap()
    );
    let source = identity.to_str().unwrap().replace('\\', "/");
    fs::write(state.join("config.toml"), &config).unwrap();
    fs::write(&identity, &second).unwrap();
    let stale = keygen(&["-y", "native.txt"]);
    let bare = first
        .lines()
        .find(|line| line.starts_with("AGE-SECRET-KEY-"))
        .unwrap();
    for (contents, count) in [
        (format!("{first}{second}"), 2),
        (format!("{bare}\n"), 1),
        (format!("# public key: {}\n{bare}\n", stale.trim()), 1),
    ] {
        fs::write(&identity, &contents).unwrap();
        let expected = keygen(&["-y", "native.txt"]);
        assert_eq!(expected.lines().count(), count);
        let rows: String = expected
            .lines()
            .map(|key| format!("{source}  {key}\n"))
            .collect();
        let output = fixture.run_no_color(&["env", "secret", "identity", "list"]);
        assert!(output.status.success() && output.stderr.is_empty());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), rows);
        assert!(fs::read_to_string(&identity).unwrap() == contents);
    }
    // Concatenated stubs keep their place. Keygen can only derive the two native entries.
    fs::write(&identity, &first).unwrap();
    let first_recipient = keygen(&["-y", "native.txt"]);
    let phone = "age1phone1qypkk9737tsjcsj8lz7wdetr53q0yacr0kqjm6en5r62zw29mzvv99sa27n9c";
    let mixed = format!("{first}# recipient: {phone}\nAGE-PLUGIN-PHONE-1EXAMPLE\n{second}");
    fs::write(&identity, &mixed).unwrap();
    let output = fixture.run_no_color(&["env", "secret", "identity", "list"]);
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{source}  {first_recipient}{source}  {phone}\n{source}  {stale}")
    );
    assert!(fs::read_to_string(&identity).unwrap() == mixed);
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
}

#[test]
fn identity_list_reads_phone_and_secure_enclave_metadata_without_external_tools() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let empty_path = fixture.0.join("empty-bin");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&empty_path).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\nage_identities=['phone.txt','se.txt']\n",
    )
    .unwrap();
    let phone = "age1phone1qypkk9737tsjcsj8lz7wdetr53q0yacr0kqjm6en5r62zw29mzvv99sa27n9c";
    let se = "age1se1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwg5dz2dp";
    fs::write(fixture.0.join("phone.txt"), format!("# recipient: {phone}\n# public age-plugin-phone identity stub\nAGE-PLUGIN-PHONE-1EXAMPLE\n")).unwrap();
    fs::write(
        fixture.0.join("se.txt"),
        format!("# public key: {se}\nAGE-PLUGIN-SE-1EXAMPLE\n"),
    )
    .unwrap();
    let blocked = fixture
        .command()
        .env("PATH", &empty_path)
        .args(["env", "secret", "identity", "list"])
        .output()
        .unwrap();
    assert!(!blocked.status.success() && blocked.stdout.is_empty());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("absolute user path"));
    fs::write(fixture.0.join("shine.config.toml"), "bad=[").unwrap();
    let paths = [fixture.0.join("phone.txt"), fixture.0.join("se.txt")];
    fs::write(
        state.join("config.toml"),
        format!(
            "schema_version=3\nage_identities={}\n",
            toml::Value::try_from(&paths).unwrap()
        ),
    )
    .unwrap();
    let output = fixture
        .command()
        .env("PATH", empty_path)
        .args(["env", "secret", "identity", "list"])
        .output()
        .unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "{}  {phone}\n{}  {se}\n",
            paths[0].display().to_string().replace('\\', "/"),
            paths[1].display().to_string().replace('\\', "/")
        )
    );
}

#[test]
fn identity_list_encodes_display_fields_preserving_source_and_config() {
    let (fixture, state) = Fixture::with_empty_state();
    let name = if cfg!(unix) {
        "identity\nFORGED=path\r\t\u{1b}\\literal中文.txt"
    } else {
        "identity中文.txt"
    };
    let identity = fixture.0.join(name);
    let original = "# recipient: age1review\u{1b}\\literal中文\nAGE-PLUGIN-PHONE-1EXAMPLE\n";
    fs::write(&identity, original).unwrap();
    let config = format!(
        "schema_version = 3\nage_identity = {}\n",
        toml::Value::String(identity.to_str().unwrap().into())
    );
    fs::write(state.join("config.toml"), &config).unwrap();
    let output = fixture.run_expect_code(&["env", "secret", "identity", "list"], 0);
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.ends_with("  age1review\\u{1b}\\literal中文\n"),
        "{text:?}"
    );
    if cfg!(unix) {
        assert!(
            text.contains("identity\\nFORGED=path\\r\\t\\u{1b}\\literal中文.txt"),
            "{text:?}"
        );
    }
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert_eq!(fs::read_to_string(identity).unwrap(), original);
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        config
    );
}

#[test]
fn proxy_list_encodes_stored_fields_without_revalidating_or_mutating_rules() {
    let (fixture, state) = Fixture::with_empty_state();
    let original = "schema_version = 3\n[[env_proxy]]\ncommand = \"probe\\nFORGED=command\\r\\t\\u001b\\\\literal中文\"\nwith = [\"TOKEN\\nFORGED=with\\u001b\", \"ALIAS=OTHER\"]\nenabled = false\n[[env_proxy]]\ncommand = \"normal\"\nwith = [\"TOKEN\"]\nenabled = true\n";
    fs::write(state.join("config.toml"), original).unwrap();
    let output = fixture.run_expect_code(&["env", "proxy", "list"], 0);
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "probe\\nFORGED=command\\r\\t\\u{1b}\\literal中文: TOKEN\\nFORGED=with\\u{1b}, ALIAS=OTHER (disabled by user)\nnormal: TOKEN (enabled, rebind required)\n"
    );
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        original
    );
    assert!(!state.join("proxy-manifest.toml").exists());
    assert!(!state.join("bin").exists());
}

#[cfg(unix)]
#[test]
fn identity_hint_round_trips_toml_and_survives_changed_directory() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let bin = fixture.0.join("test-bin");
    fs::create_dir_all(&bin).unwrap();
    let keygen = bin.join("age-keygen");
    // Public placeholder only: no real keys, device interaction or external keygen.
    fs::write(
        &keygen,
        r#"#!/bin/sh
if [ "$1" = -y ]; then
    read -r key && [ "$key" = AGE-SECRET-KEY-1FIXTURE ] || exit 92
    echo age1derived
    exit 0
fi
[ "$1" = -o ] && [ "$#" = 2 ] || exit 91
printf '%s\n' '# recipient: age1reviewplaceholder' 'AGE-SECRET-KEY-1FIXTURE' > "$2"
printf 'called\n' >> "$SHINE_TEST_KEYGEN_LOG"
"#,
    )
    .unwrap();
    fs::set_permissions(&keygen, fs::Permissions::from_mode(0o755)).unwrap();
    let log = fixture.0.join("keygen.log");
    let relative = PathBuf::from("keys/space ' quote\" back\\slash $HOME/identity.txt");
    let expected = fs::canonicalize(&fixture.0).unwrap().join(&relative);
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let output = fixture
        .command()
        .env("PATH", &path)
        .env("SHINE_TEST_KEYGEN_LOG", &log)
        .env("NO_COLOR", "1")
        .args(["env", "secret", "identity", "init", "--output"])
        .arg(&relative)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let original = fs::read(&expected).unwrap();
    assert_eq!(
        original,
        b"# recipient: age1reviewplaceholder\nAGE-SECRET-KEY-1FIXTURE\n"
    );
    assert_eq!(fs::read_to_string(&log).unwrap(), "called\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let assignment = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Set age_identity = "))
        .and_then(|line| line.strip_suffix(" in config.toml so shine can find this identity."))
        .unwrap();
    let snippet = format!("age_identity = {assignment}\n");
    let parsed: toml::Value = toml::from_str(&snippet).unwrap();
    let value = parsed["age_identity"].as_str().unwrap();
    assert!(std::path::Path::new(value).is_absolute());
    assert_eq!(std::path::Path::new(value), expected);
    let state = fixture.0.join("state");
    assert!(
        !state.join("config.toml").exists(),
        "init must not apply its config hint"
    );
    fs::create_dir_all(&state).unwrap();
    fs::write(
        state.join("config.toml"),
        format!("schema_version = 3\n{snippet}"),
    )
    .unwrap();
    let elsewhere = fixture.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    for cwd in [&fixture.0, &elsewhere] {
        let listed = fixture
            .command()
            .current_dir(cwd)
            .env("PATH", &path)
            .env("NO_COLOR", "1")
            .args(["env", "secret", "identity", "list"])
            .output()
            .unwrap();
        assert_eq!(listed.status.code(), Some(0), "{listed:?}");
        assert!(listed.stderr.is_empty(), "{listed:?}");
        assert_eq!(
            String::from_utf8(listed.stdout).unwrap(),
            format!("{}  age1derived\n", expected.to_string_lossy())
        );
    }
    assert_eq!(fs::read(expected).unwrap(), original);
    assert_eq!(fs::read_to_string(log).unwrap(), "called\n");
}

#[cfg(unix)]
#[test]
fn identity_init_encodes_result_rows_preserving_argv_and_multiline_toml_hint() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let bin = fixture.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let keygen = bin.join("age-keygen");
    // Public comment only; this substitute never creates or accesses a real key.
    fs::write(&keygen, "#!/bin/sh\n[ \"$1\" = '-o' ] && [ \"$#\" = 2 ] || exit 91\nprintf '%s' \"$2\" > \"$SHINE_TEST_ARGV\"\nprintf '# recipient: age1review\\033\\\\literal中文\\n' > \"$2\"\n").unwrap();
    fs::set_permissions(&keygen, fs::Permissions::from_mode(0o700)).unwrap();
    let identity = fixture
        .0
        .join("identity\nFORGED=init\r\t\u{1b}\\literal中文.txt");
    let argv = fixture.0.join("argv");
    let output = fixture
        .command()
        .env("PATH", &bin)
        .env("SHINE_TEST_ARGV", &argv)
        .env("NO_COLOR", "1")
        .args(["env", "secret", "identity", "init", "--output"])
        .arg(&identity)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let staged = PathBuf::from(fs::read_to_string(argv).unwrap());
    assert_ne!(staged, identity);
    assert_eq!(
        staged.parent().unwrap().parent().unwrap(),
        identity.parent().unwrap().canonicalize().unwrap()
    );
    assert!(!staged.exists());
    assert_eq!(
        fs::read_to_string(&identity).unwrap(),
        "# recipient: age1review\u{1b}\\literal中文\n"
    );
    let text = String::from_utf8(output.stdout).unwrap();
    let mut rows = text.lines();
    assert!(
        rows.next()
            .unwrap()
            .ends_with("identity\\nFORGED=init\\r\\t\\u{1b}\\literal中文.txt"),
        "{text:?}"
    );
    assert_eq!(
        rows.next().unwrap(),
        "  recipient: age1review\\u{1b}\\literal中文"
    );
    // TOML may deliberately span lines; it must still refer to the original file.
    let assignment = text
        .split_once("Set age_identity = ")
        .unwrap()
        .1
        .strip_suffix(" in config.toml so shine can find this identity.\n")
        .unwrap();
    let config: toml::Value = toml::from_str(&format!("age_identity = {assignment}\n")).unwrap();
    assert_eq!(
        PathBuf::from(config["age_identity"].as_str().unwrap()),
        fs::canonicalize(identity).unwrap()
    );
    assert!(!fixture.0.join("state/config.toml").exists());
}

#[cfg(unix)]
#[test]
fn identity_hint_survives_working_directory_removed_by_keygen() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let work = fixture.0.join("work");
    let bin = fixture.0.join("bin");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let keygen = bin.join("age-keygen");
    // Keep the output outside the directory removed by this isolated substitute.
    fs::write(
        &keygen,
        r#"#!/bin/sh
if [ "$1" = -y ]; then
    read -r key && [ "$key" = AGE-SECRET-KEY-1FIXTURE ] || exit 92
    echo age1derived
    exit 0
fi
[ "$1" = -o ] && [ "$#" = 2 ] || exit 91
case "$2" in /*/.shine-identity-*/identity.txt) ;; *) exit 91 ;; esac
printf '%s\n' '# recipient: age1reviewplaceholder' 'AGE-SECRET-KEY-1FIXTURE' > "$2"
printf 'called\n' >> "$SHINE_TEST_KEYGEN_LOG"
/bin/rmdir "$SHINE_TEST_CWD"
"#,
    )
    .unwrap();
    fs::set_permissions(&keygen, fs::Permissions::from_mode(0o755)).unwrap();
    let log = fixture.0.join("keygen.log");
    let output = fixture
        .command()
        .current_dir(&work)
        .env("PATH", &bin)
        .env("SHINE_TEST_CWD", &work)
        .env("SHINE_TEST_KEYGEN_LOG", &log)
        .env("NO_COLOR", "1")
        .args([
            "env",
            "secret",
            "identity",
            "init",
            "--output",
            "../identity.txt",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(!work.exists());
    assert_eq!(fs::read_to_string(&log).unwrap(), "called\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("generated age identity at ../identity.txt"),
        "{stdout}"
    );
    let value = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Set age_identity = "))
        .and_then(|line| line.strip_suffix(" in config.toml so shine can find this identity."))
        .unwrap();
    let snippet = format!("age_identity = {value}\n");
    let parsed: toml::Value = toml::from_str(&snippet).unwrap();
    let hinted = std::path::Path::new(parsed["age_identity"].as_str().unwrap());
    assert!(hinted.is_absolute());
    assert_eq!(
        hinted,
        fs::canonicalize(fixture.0.join("identity.txt")).unwrap()
    );
    assert_eq!(
        fs::read(hinted).unwrap(),
        b"# recipient: age1reviewplaceholder\nAGE-SECRET-KEY-1FIXTURE\n"
    );
    let state = fixture.0.join("state");
    assert!(!state.join("config.toml").exists());
    fs::create_dir_all(&state).unwrap();
    fs::write(
        state.join("config.toml"),
        format!("schema_version = 3\n{snippet}"),
    )
    .unwrap();
    let listed = fixture
        .command()
        .env("PATH", &bin)
        .args(["env", "secret", "identity", "list"])
        .output()
        .unwrap();
    assert_eq!(listed.status.code(), Some(0), "{listed:?}");
    assert!(listed.stderr.is_empty(), "{listed:?}");
    assert!(String::from_utf8_lossy(&listed.stdout).contains("age1derived"));
    assert_eq!(fs::read_to_string(log).unwrap(), "called\n");
}

#[test]
fn sys_list_help_describes_live_current_os_checks() {
    let fixture = Fixture::new();
    for args in [vec!["sys", "--help"], vec!["sys", "list", "--help"]] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            help.contains(
                "Check software, enabled resources and connected Shell startup on this OS"
            ),
            "{args:?}: {help}"
        );
        assert!(
            !help.contains("Show system bootstrap items previously initialized by shine"),
            "{args:?}: {help}"
        );
        assert!(
            !fixture.0.join("state").exists(),
            "{args:?} initialized state"
        );
    }
}

#[test]
fn uninstall_help_describes_default_cleanup_and_rejects_removed_purge() {
    let fixture = Fixture::new();
    for (args, expected) in [
        (
            vec!["uninstall"],
            "App targets preserve preset files without verified cache ownership",
        ),
        (
            vec!["app", "uninstall"],
            "Remove the App manifest only when no installation records remain",
        ),
        (
            vec!["shell", "uninstall"],
            "Preserve extra files and files still needed by installed sibling commands",
        ),
    ] {
        for flag in ["--help", "-h"] {
            let output = fixture.command().args(&args).arg(flag).output().unwrap();
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            let help = String::from_utf8(output.stdout).unwrap();
            let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(help.contains("Internal cleanup is included"), "{help}");
            assert!(help.contains(expected), "{help}");
            assert!(help.contains("External preset sources"), "{help}");
            assert!(!help.contains("--purge"), "{help}");
        }
        let output = fixture
            .command()
            .args(&args)
            .args(["demo", "--purge"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected argument '--purge'"));
        assert!(output.stdout.is_empty());
        assert!(!fixture.0.join("state").exists());
    }
}

#[test]
fn app_uninstall_defaults_to_reviewed_internal_cleanup() {
    use shine_core::install::{AppEntry, AppInstallStrategy, AppManifest};
    for args in [
        vec!["uninstall", "app/git"],
        vec!["app", "uninstall", "git"],
        vec!["app", "uninstall"],
    ] {
        for external in [false, true] {
            let fixture = Fixture::new();
            fixture.cache_stable_version("home/.shine");
            fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
            let state = fixture.0.join("home/.shine");
            let cache = state.join("presets/app/git");
            let sibling = state.join("presets/app/sibling");
            fs::create_dir_all(&cache).unwrap();
            fs::create_dir_all(&sibling).unwrap();
            fs::write(cache.join("extra.txt"), "extra cache").unwrap();
            fs::write(sibling.join("extra.txt"), "sibling cache").unwrap();
            fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
            let manifest = AppManifest {
                entries: vec![AppEntry {
                    source: "app/git/gitconfig".to_string(),
                    destination: fixture.0.join("missing-config"),
                    backup: None,
                    content_hash: 1,
                    install_strategy: AppInstallStrategy::Copy,
                    uses_env: false,
                    requires_admin: false,
                }],
                ..AppManifest::default()
            };
            let receipt = toml::to_string(&manifest).unwrap();
            fs::write(state.join("app-manifest.toml"), &receipt).unwrap();
            let run = |flags: &[&str]| {
                let mut command = fixture.implicit_home();
                if external {
                    command.env("SHINE_PRESETS", state.join("presets"));
                }
                command.args(&args).args(flags).output().unwrap()
            };
            let preview = run(&["--dry-run"]);
            assert_eq!(
                preview.status.code(),
                Some(0),
                "{args:?} external={external}: {preview:?}"
            );
            let preview_text = String::from_utf8_lossy(&preview.stdout);
            assert!(!preview_text.contains("purged"), "{preview_text}");
            assert!(
                !preview_text.contains("preset cache removed"),
                "{preview_text}"
            );
            assert_eq!(
                preview_text.contains("cache ownership could not be verified"),
                !external,
                "{preview_text}"
            );
            assert_eq!(
                fs::read_to_string(state.join("app-manifest.toml")).unwrap(),
                receipt
            );
            assert_eq!(fs::read(cache.join("extra.txt")).unwrap(), b"extra cache");
            let denied = run(&[]);
            assert_eq!(denied.status.code(), Some(1), "{denied:?}");
            assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
            assert_eq!(fs::read(cache.join("extra.txt")).unwrap(), b"extra cache");
            assert_eq!(
                fs::read_to_string(state.join("app-manifest.toml")).unwrap(),
                receipt
            );
            let removed = run(&["--yes"]);
            assert_eq!(
                removed.status.code(),
                Some(0),
                "{args:?} external={external}: {removed:?}"
            );
            let removed_text = String::from_utf8_lossy(&removed.stdout);
            assert!(!removed_text.contains("would remove"), "{removed_text}");
            assert_eq!(
                removed_text.contains("cache ownership could not be verified"),
                !external,
                "{removed_text}"
            );
            assert!(
                removed_text.contains("empty App manifest removed"),
                "{removed_text}"
            );
            assert_eq!(fs::read(cache.join("extra.txt")).unwrap(), b"extra cache");
            assert_eq!(
                fs::read(sibling.join("extra.txt")).unwrap(),
                b"sibling cache"
            );
            assert!(!state.join("app-manifest.toml").exists());
            assert_eq!(
                fs::read(state.join("config.toml")).unwrap(),
                b"schema_version = 3\n"
            );
        }
    }
}

#[test]
fn app_uninstall_review_uses_the_installed_strategy_after_a_preset_edit() {
    for installed_json in [false, true] {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
        let presets = fixture.0.join("presets");
        let app = presets.join("app/demo");
        fs::create_dir_all(&app).unwrap();
        let source = app.join("config");
        let json = r#"{"key":1}"#;
        let configure = |merge: bool| {
            let base = "metadata_schema_version=2\ndest='~/demo'\n[[files]]\nsource='config'\n";
            let mode = if merge {
                "install_mode='json-merge'\nmanaged_keys=['key']\n"
            } else {
                ""
            };
            fs::write(app.join("shine.toml"), format!("{base}{mode}")).unwrap();
            fs::write(&source, if merge { json } else { "text" }).unwrap();
        };
        let run = |args: &[&str]| fixture.run_with_presets(&presets, args);
        configure(installed_json);
        let installed = run(&["app", "install", "demo", "--yes"]);
        assert!(installed.status.success(), "{installed:?}");
        let dest = fixture.0.join("home/demo/config");
        if installed_json {
            fs::write(&dest, r#"{"key":1,"user":2}"#).unwrap();
        }
        configure(!installed_json);
        let before = fs::read(&dest).unwrap();
        let guard = fixture.0.join("state/app-manifest.toml");
        let receipts = fs::read(&guard).unwrap();
        let edited = if installed_json {
            r#"{"key":3,"user":2}"#
        } else {
            "local edit"
        };
        fs::write(&dest, edited).unwrap();
        let protected = run(&["app", "uninstall", "demo", "--yes"]);
        assert!(!protected.status.success(), "{protected:?}");
        assert_stdout_contains(&protected, "app_user_modified");
        assert_eq!(fs::read_to_string(&dest).unwrap(), edited);
        assert_eq!(fs::read(&guard).unwrap(), receipts);
        fs::write(&dest, &before).unwrap();
        let preview = run(&["app", "uninstall", "demo", "--dry-run"]);
        assert!(preview.status.success(), "{preview:?}");
        assert_stdout_contains(&preview, "would remove empty App manifest");
        assert_eq!(fs::read(&guard).unwrap(), receipts);
        assert_eq!(fs::read(&dest).unwrap(), before);
        let removed = run(&["app", "uninstall", "demo", "--yes"]);
        assert!(removed.status.success(), "{removed:?}");
        let text = String::from_utf8_lossy(&removed.stdout);
        assert!(!text.contains("app_user_modified"), "{text}");
        assert!(text.contains("empty App manifest removed"), "{text}");
        assert!(!guard.exists());
        if installed_json {
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&fs::read(dest).unwrap()).unwrap(),
                serde_json::json!({"user":2})
            );
        } else {
            assert!(!dest.exists());
        }
    }
}

#[test]
fn app_uninstall_category_retry_reviews_only_the_empty_manifest() {
    let fixture = Fixture::new();
    fixture.cache_stable_version("home/.shine");
    let state = fixture.0.join("home/.shine");
    fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
    let sibling = state.join("presets/app/sibling/extra");
    fs::create_dir_all(sibling.parent().unwrap()).unwrap();
    fs::write(&sibling, "keep").unwrap();
    let selected_cache = state.join("presets/app/git/extra");
    fs::create_dir_all(selected_cache.parent().unwrap()).unwrap();
    fs::write(&selected_cache, "keep").unwrap();
    let guard = state.join("app-manifest.toml");
    let empty = "schema_version = 2\nentries = []\n";
    fs::write(&guard, empty).unwrap();
    let run = |flags: &[&str]| {
        fixture
            .implicit_home()
            .args(["app", "uninstall", "git"])
            .args(flags)
            .output()
            .unwrap()
    };
    let preview = run(&["--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_stdout_contains(&preview, "would remove empty App manifest");
    let declined = run(&[]);
    assert!(!declined.status.success(), "{declined:?}");
    assert_eq!(fs::read_to_string(&guard).unwrap(), empty);
    // A pending transaction still owns the guard, even when the manifest is empty.
    let journal = state.join("app-operation-journal.toml");
    fs::write(&journal, "interrupted").unwrap();
    let blocked = run(&["--yes"]);
    assert!(!blocked.status.success(), "{blocked:?}");
    assert_eq!(fs::read_to_string(&guard).unwrap(), empty);
    assert_eq!(fs::read(&journal).unwrap(), b"interrupted");
    fs::remove_file(journal).unwrap();
    let done = run(&["--yes"]);
    assert!(done.status.success(), "{done:?}");
    assert_stdout_contains(&done, "empty App manifest removed");
    assert!(!guard.exists());
    assert_eq!(fs::read(&selected_cache).unwrap(), b"keep");
    assert_eq!(fs::read(&sibling).unwrap(), b"keep");
    let repeat = run(&["--yes"]);
    assert!(repeat.status.success(), "{repeat:?}");
    assert!(!guard.exists());
}

#[test]
fn failed_json_removal_does_not_announce_or_delete_empty_app_manifest() {
    use shine_core::install::{AppEntry, AppInstallStrategy, AppManifest};
    let (fixture, state) = Fixture::with_empty_state();
    let destination = fixture.0.join("invalid.json");
    fs::write(&destination, "user edit").unwrap();
    let manifest = AppManifest {
        entries: vec![AppEntry {
            source: "app/retired/file.json".into(),
            destination: destination.clone(),
            backup: None,
            content_hash: 1,
            install_strategy: AppInstallStrategy::JsonMerge {
                managed_keys: vec!["key".into()],
                personal_keys: Default::default(),
            },
            uses_env: false,
            requires_admin: false,
        }],
        ..AppManifest::default()
    };
    let guard = state.join("app-manifest.toml");
    fs::write(&guard, toml::to_string_pretty(&manifest).unwrap()).unwrap();
    for flag in ["--dry-run", "--yes"] {
        let output = fixture.run(&["app", "uninstall", "retired", "--force", flag]);
        assert!(!output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("empty App manifest"), "{stdout}");
        assert_eq!(fs::read_to_string(&destination).unwrap(), "user edit");
        assert_eq!(
            toml::from_str::<AppManifest>(&fs::read_to_string(&guard).unwrap()).unwrap(),
            manifest
        );
    }
}

#[test]
fn whole_app_cleanup_keeps_protected_receipts_for_forced_retry() {
    use shine_core::install::{AppEntry, AppInstallStrategy, AppManifest, hash_content};
    for mixed in [false, true] {
        let fixture = Fixture::new();
        fixture.cache_stable_version("home/.shine");
        let state = fixture.0.join("home/.shine");
        let cache = state.join("presets/app/git");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("extra.txt"), "extra cache").unwrap();
        fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
        fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
        let protected = fixture.0.join("protected");
        let backup = fixture.0.join("protected.shine.bak");
        let normal = fixture.0.join("normal");
        fs::write(&protected, "user edit").unwrap();
        fs::write(&backup, "original").unwrap();
        let entry = AppEntry {
            source: "app/git/gitconfig".into(),
            destination: protected.clone(),
            backup: Some(backup.clone()),
            content_hash: hash_content(b"installed"),
            install_strategy: AppInstallStrategy::Copy,
            uses_env: false,
            requires_admin: false,
        };
        let mut manifest = AppManifest {
            entries: vec![entry.clone()],
            ..AppManifest::default()
        };
        if mixed {
            fs::write(&normal, "installed").unwrap();
            manifest.entries.push(AppEntry {
                source: "app/git/normal".into(),
                destination: normal.clone(),
                backup: None,
                ..entry.clone()
            });
        }
        let manifest_path = state.join("app-manifest.toml");
        let original_manifest = toml::to_string(&manifest).unwrap();
        fs::write(&manifest_path, &original_manifest).unwrap();
        let run = |flags: &[&str]| {
            fixture
                .implicit_home()
                .args(["app", "uninstall"])
                .args(flags)
                .output()
                .unwrap()
        };
        let preview = run(&["--dry-run"]);
        assert_eq!(preview.status.code(), Some(0), "{preview:?}");
        let text = String::from_utf8_lossy(&preview.stdout);
        assert!(
            text.contains("cache ownership could not be verified"),
            "{text}"
        );
        assert!(!text.contains("empty App manifest"), "{text}");
        assert!(!text.contains("purged"), "{text}");
        assert_eq!(
            fs::read_to_string(&manifest_path).unwrap(),
            original_manifest
        );
        let removed = run(&["--yes"]);
        assert_eq!(removed.status.code(), Some(1), "{removed:?}");
        assert!(removed.stderr.is_empty(), "{removed:?}");
        let text = String::from_utf8_lossy(&removed.stdout);
        assert!(text.contains("Uninstall incomplete"), "{text}");
        assert!(text.contains("installation receipts retained"), "{text}");
        assert!(
            text.contains("cache ownership could not be verified"),
            "{text}"
        );
        assert!(!text.contains("empty App manifest removed"), "{text}");
        let remaining: AppManifest =
            toml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(remaining.entries, vec![entry]);
        assert_eq!(fs::read(&protected).unwrap(), b"user edit");
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        assert!(!normal.exists());
        assert_eq!(fs::read(cache.join("extra.txt")).unwrap(), b"extra cache");
        let repeated = run(&["--yes"]);
        assert_eq!(repeated.status.code(), Some(1), "{repeated:?}");
        assert!(!String::from_utf8_lossy(&repeated.stdout).contains("preset cache removed"));
        let forced_preview = run(&["--force", "--dry-run"]);
        assert_eq!(forced_preview.status.code(), Some(0), "{forced_preview:?}");
        assert!(
            String::from_utf8_lossy(&forced_preview.stdout)
                .contains("would remove empty App manifest")
        );
        assert!(manifest_path.exists());
        assert_eq!(fs::read(&protected).unwrap(), b"user edit");
        let forced = run(&["--force", "--yes"]);
        assert_eq!(forced.status.code(), Some(0), "{forced:?}");
        assert!(String::from_utf8_lossy(&forced.stdout).contains("empty App manifest removed"));
        assert_eq!(fs::read(&protected).unwrap(), b"original");
        assert!(!backup.exists());
        assert!(!manifest_path.exists());
    }
}

#[test]
fn shell_category_then_whole_uninstall_cleans_remaining_profile_with_approval() {
    fn config_files(dir: &std::path::Path, files: &mut Vec<PathBuf>) {
        for item in fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            if item.file_type().unwrap().is_dir() {
                config_files(&item.path(), files);
            } else if fs::read_to_string(item.path())
                .is_ok_and(|text| text.contains("# >>> shine >>>"))
            {
                files.push(item.path());
            }
        }
    }
    for category_args in [
        vec!["shell", "uninstall", "proxy"],
        vec!["uninstall", "shell/proxy"],
    ] {
        let fixture = Fixture::new();
        fixture.cache_stable_version("home/.shine");
        fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
        let installed = fixture
            .implicit_home()
            .args(["shell", "install", "proxy", "--yes"])
            .output()
            .unwrap();
        assert_eq!(installed.status.code(), Some(0), "{installed:?}");
        let removed = fixture
            .implicit_home()
            .args(&category_args)
            .arg("--yes")
            .output()
            .unwrap();
        assert_eq!(removed.status.code(), Some(0), "{removed:?}");
        let state = fixture.0.join("home/.shine");
        let manifest = state.join("shell-manifest.toml");
        let manifest_before = fs::read(&manifest).unwrap();
        let profile = fs::read_dir(state.join("shell"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("profile.")
            })
            .unwrap();
        let profile_before = fs::read(&profile).unwrap();
        let mut configs = Vec::new();
        config_files(&fixture.0.join("home"), &mut configs);
        assert!(!configs.is_empty());
        let before = configs
            .iter()
            .map(|path| {
                let mut content = fs::read_to_string(path).unwrap();
                content.push_str("\n# user setting survives\n");
                fs::write(path, &content).unwrap();
                content.into_bytes()
            })
            .collect::<Vec<_>>();
        for flags in [vec!["--dry-run"], vec![]] {
            let output = fixture
                .implicit_home()
                .args(["shell", "uninstall"])
                .args(&flags)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(if flags.is_empty() { 1 } else { 0 }),
                "{output:?}"
            );
            if flags.is_empty() {
                assert!(String::from_utf8_lossy(&output.stderr).contains("approval requires"));
            }
            assert_eq!(fs::read(&profile).unwrap(), profile_before);
            assert_eq!(fs::read(&manifest).unwrap(), manifest_before);
            for (path, content) in configs.iter().zip(&before) {
                assert_eq!(fs::read(path).unwrap(), *content);
            }
        }
        let removed = fixture
            .implicit_home()
            .args(["shell", "uninstall", "--yes"])
            .output()
            .unwrap();
        assert_eq!(removed.status.code(), Some(0), "{removed:?}");
        assert!(removed.stderr.is_empty(), "{removed:?}");
        assert!(!profile.exists());
        assert!(String::from_utf8_lossy(&removed.stdout).contains("Uninstall complete"));
        for path in &configs {
            let content = fs::read_to_string(path).unwrap();
            assert!(content.contains("# user setting survives"));
            assert!(!content.contains("# >>> shine >>>"));
        }
        let repeated = fixture
            .implicit_home()
            .args(["shell", "uninstall", "--yes"])
            .output()
            .unwrap();
        assert_eq!(repeated.status.code(), Some(0), "{repeated:?}");
    }
}

#[test]
fn shell_uninstall_defaults_to_cleanup_without_widening_target_scope() {
    for args in [
        vec!["uninstall", "shell/utils/shine-env-export"],
        vec!["shell", "uninstall", "utils/shine-env-export"],
        vec!["shell", "uninstall"],
    ] {
        let fixture = Fixture::new();
        fixture.cache_stable_version("home/.shine");
        fs::write(fixture.0.join("shine.config.toml"), "schema_version = 3\n").unwrap();
        for target in ["utils/shine-env-export", "utils/shine-theme-sync"] {
            let installed = fixture
                .implicit_home()
                .args(["shell", "install", target, "--yes"])
                .output()
                .unwrap();
            assert_eq!(installed.status.code(), Some(0), "{installed:?}");
        }
        let state = fixture.0.join("home/.shine");
        let extra = state.join("presets/shell/utils/extra.txt");
        fs::write(&extra, "extra cache").unwrap();
        let selected = cli::bin_links::command_path_for_name(
            &state.join("bin"),
            std::ffi::OsStr::new("shine-env-export"),
        );
        let sibling = cli::bin_links::command_path_for_name(
            &state.join("bin"),
            std::ffi::OsStr::new("shine-theme-sync"),
        );
        let preview = fixture
            .implicit_home()
            .args(&args)
            .arg("--dry-run")
            .output()
            .unwrap();
        assert_eq!(preview.status.code(), Some(0), "{preview:?}");
        assert!(selected.exists());
        assert!(sibling.exists());
        assert_eq!(fs::read(&extra).unwrap(), b"extra cache");
        let denied = fixture.implicit_home().args(&args).output().unwrap();
        assert_eq!(denied.status.code(), Some(1), "{denied:?}");
        assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
        assert!(selected.exists());
        assert_eq!(fs::read(&extra).unwrap(), b"extra cache");
        let removed = fixture
            .implicit_home()
            .args(&args)
            .arg("--yes")
            .output()
            .unwrap();
        assert_eq!(removed.status.code(), Some(0), "{removed:?}");
        assert!(
            fs::symlink_metadata(&selected)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        );
        if args.len() == 2 && args[0] == "shell" {
            assert_eq!(fs::read(&extra).unwrap(), b"extra cache");
            assert!(!state.join("bin").exists());
        } else {
            assert!(sibling.exists());
            assert_eq!(fs::read(&extra).unwrap(), b"extra cache");
        }
        assert!(state.join("config.toml").exists());
    }
}

#[test]
fn shell_uninstall_help_describes_inventory_and_cleanup_scope() {
    let fixture = Fixture::new();
    for args in [
        vec!["shell", "--help"],
        vec!["shell", "uninstall", "--help"],
    ] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            help.contains("Run 'shine list' to see installed resources"),
            "{args:?}: {help}"
        );
        assert!(
            !help.contains("Run 'shine shell list' to see installed categories"),
            "{args:?}: {help}"
        );
        if args.contains(&"uninstall") {
            assert_eq!(
                help.matches("Run 'shine list' to see installed resources")
                    .count(),
                2,
                "{help}"
            );
            for text in [
                "remove only verified, unchanged Shell cache files",
                "Preserve extra files and files still needed by installed sibling commands",
                "External preset sources and config.toml are preserved",
            ] {
                assert!(help.contains(text), "{help}");
            }
            assert!(
                !help.contains("Also remove empty managed directories after uninstall"),
                "{help}"
            );
        }
        assert!(
            !fixture.0.join("state").exists(),
            "{args:?} initialized state"
        );
    }
}

#[test]
fn invalid_trust_store_notices_encode_paths_without_repairing_state() {
    for directory in [false, true] {
        let f = display_path_fixture();
        let state = f.0.join("state");
        fs::create_dir(&state).unwrap();
        fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
        let store = state.join("trust.toml");
        let invalid = "SECRET='PRIVATE_TRUST_CANARY' invalid\n";
        if directory {
            fs::create_dir(&store).unwrap();
        } else {
            fs::write(&store, invalid).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let out = f.run(&["trust", "list"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(
            !text.contains(['\r', '\t', '\u{1b}']) && !text.contains("\nFORGED"),
            "{text:?}"
        );
        assert!(text.contains("trust.toml") && !text.contains("PRIVATE_TRUST_CANARY"));
        if directory {
            assert!(store.is_dir());
        } else {
            assert_eq!(fs::read_to_string(&store).unwrap(), invalid);
        }
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            "schema_version=3\n"
        );
    }
}

#[test]
fn self_uninstall_pending_recovery_never_approves_or_removes_state() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "[broken").unwrap();
    let state = fixture.0.join("state");
    fs::create_dir_all(&state).unwrap();
    let journal = state.join("app-operation-journal.toml");
    fs::write(&journal, "incomplete action").unwrap();
    for flag in ["--dry-run", "--yes"] {
        let result = fixture.run(&["self", "uninstall", flag]);
        assert!(!result.status.success(), "{result:?}");
        assert_stderr_contains(&result, "shine app recover");
        assert_eq!(fs::read(&journal).unwrap(), b"incomplete action");
        assert!(!state.join("config.toml").exists());
    }
}

#[cfg(unix)]
#[test]
fn self_uninstall_preserves_a_shell_loader_owned_by_another_configuration() {
    let fixture = Fixture::new();
    let paths = uninstall_manager_path(&fixture);
    let home = fixture.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let profile = home.join(".bashrc");
    let original = "before\r\n# >>> shine >>>\r\nsource \"$HOME/other/shell/profile.sh\"\r\n# <<< shine <<<\r\nafter\r\n";
    fs::write(&profile, original).unwrap();
    let state = fixture.0.join("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    for flag in ["--dry-run", "--yes"] {
        let result = fixture
            .command()
            .env("SHELL", "bash")
            .env("PATH", &paths)
            .args(["self", "uninstall", flag])
            .output()
            .unwrap();
        assert_eq!(result.status.success(), flag == "--dry-run", "{result:?}");
        assert_stdout_contains(&result, "Retain shared startup");
        assert_eq!(fs::read(&profile).unwrap(), original.as_bytes());
        assert!(!state.join("shell-operation-journal.toml").exists());
    }
}

#[cfg(unix)]
fn uninstall_manager_path(fixture: &Fixture) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;
    let tools = fixture.0.join("tools");
    fs::create_dir(&tools).unwrap();
    let (name, answer) = if cfg!(target_os = "macos") {
        ("launchctl", "")
    } else {
        (
            "systemctl",
            "LoadState=not-found\nActiveState=inactive\nUnitFileState=",
        )
    };
    let manager = tools.join(name);
    fs::write(&manager, format!("#!/bin/sh\nprintf '%s\\n' '{answer}'\n")).unwrap();
    fs::set_permissions(manager, fs::Permissions::from_mode(0o755)).unwrap();
    std::env::join_paths(
        std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap()
}

#[cfg(unix)]
#[track_caller]
fn wait_for_uninstall_lock(
    child: &mut std::process::Child,
    probe: &fs::File,
    name: &str,
    poll_ms: u64,
) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match probe.try_lock() {
            Err(fs::TryLockError::WouldBlock) => return,
            Err(error) => panic!("checking {name}: {error}"),
            Ok(()) => probe.unlock().unwrap(),
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "uninstall exited before locking {name}"
        );
        assert!(
            Instant::now() < deadline,
            "uninstall did not acquire {name}"
        );
        std::thread::sleep(Duration::from_millis(poll_ms));
    }
}

#[cfg(unix)]
#[test]
fn f16_manual_overlay_switch_during_final_uninstall_keeps_recovery_inputs() {
    let f = Fixture::new();
    let path = uninstall_manager_path(&f);
    let state = f.0.join("state");
    let copy = f.0.join("program/shine");
    let user = state.join("config.toml");
    let receipt = state.join("self-installed.json");
    let marker = state.join("app-secret-fingerprint.key");
    let journal = state.join(".shine-overlay-clone-switch.json");
    fs::create_dir(&state).unwrap();
    fs::create_dir(f.0.join("manual")).unwrap();
    fs::write(&user, "schema_version=3\npresets_overlay_dir='../manual'\n").unwrap();
    f.run_expect_code(&["self", "install", "--dest", copy.to_str().unwrap()], 0);
    fs::write(&marker, [9; 32]).unwrap();
    let original = fs::read(&user).unwrap();
    let recorded = fs::read(&receipt).unwrap();
    let uninstall = || {
        f.command()
            .env("PATH", &path)
            .args(["self", "uninstall", "--yes"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let blocker = fs::File::create(state.join("trust.lock")).unwrap();
    blocker.try_lock().unwrap();
    let probe = fs::File::create(state.join("sys-lifecycle.lock")).unwrap();
    let mut child = uninstall();
    wait_for_uninstall_lock(&mut child, &probe, "sys-lifecycle.lock", 10);
    fs::write(&journal, "interrupted").unwrap();
    drop(blocker);
    let result = child.wait_with_output().unwrap();
    assert_failed_with(&result, "shine preset pull");
    assert_eq!(fs::read(&user).unwrap(), original);
    assert_eq!(fs::read(&receipt).unwrap(), recorded);
    assert_eq!(fs::read(&marker).unwrap(), [9; 32]);
    assert_eq!(fs::read(&journal).unwrap(), b"interrupted");
    assert!(copy.is_file());
    fs::remove_file(journal).unwrap();
    let retry = uninstall().wait_with_output().unwrap();
    assert!(retry.status.success(), "{retry:?}");
    assert!(!copy.exists() && !receipt.exists() && !marker.exists());
}

#[cfg(unix)]
#[test]
fn f16_self_uninstall_queries_the_service_outside_final_locks() {
    if let Some(state) = std::env::var_os("SHINE_TEST_SERVICE_LOCKS") {
        let state = PathBuf::from(state);
        for name in ["config-write.lock", "app-lifecycle.lock"] {
            let probe = fs::File::options()
                .create(true)
                .append(true)
                .open(state.join(name))
                .unwrap();
            probe
                .try_lock()
                .expect("service queried under a final cleanup lock");
        }
        fs::write(state.join("observed"), "ok").unwrap();
        return;
    }
    let f = Fixture::new();
    let path = uninstall_manager_path(&f);
    let state = f.0.join("state");
    let copy = f.0.join("program/shine");
    f.run_expect_code(&["self", "install", "--dest", copy.to_str().unwrap()], 0);
    let manager = fs::read_dir(f.0.join("tools"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let script = fs::read_to_string(&manager).unwrap().replacen(
        "#!/bin/sh\n", "#!/bin/sh\n\"$SHINE_TEST_PROBE\" --exact f16_self_uninstall_queries_the_service_outside_final_locks >&2 || exit 1\n", 1);
    fs::write(manager, script).unwrap();
    let result = f
        .command()
        .env("PATH", path)
        .env("SHINE_TEST_PROBE", std::env::current_exe().unwrap())
        .env("SHINE_TEST_SERVICE_LOCKS", &state)
        .args(["self", "uninstall", "--yes"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(state.join("observed").exists() && !copy.exists());
}

#[cfg(unix)]
mod self_uninstall_profiles {
    use super::*;
    use std::path::Path;

    // SHELL, generated script, account startup file.
    type Profile = (&'static str, &'static str, &'static str);
    const ZSH: Profile = ("/bin/zsh", "profile.sh", ".zshrc");
    const FISH: Profile = ("/bin/fish", "config.fish", ".config/fish/config.fish");
    const POWERSHELL: Profile = (
        "/bin/pwsh",
        "profile.ps1",
        ".config/powershell/Microsoft.PowerShell_profile.ps1",
    );

    struct Installation {
        fixture: Fixture,
        copy: PathBuf,
        state: PathBuf,
    }

    impl Installation {
        fn new() -> Self {
            let fixture = Fixture::new();
            uninstall_manager_path(&fixture);
            let installation = Self {
                copy: fixture.0.join("installed/shine"),
                state: fixture.0.join("state"),
                fixture,
            };
            installation.install(&installation.copy);
            installation
        }

        fn command(&self, exe: &Path, shell: &str) -> Command {
            let tools = self.fixture.0.join("tools");
            let path = std::env::join_paths([tools, "/usr/bin".into(), "/bin".into()]).unwrap();
            let mut command = self.fixture.configure(Command::new(exe));
            command
                .env("PATH", path)
                .env("SHELL", shell)
                .env_remove("SUDO_USER")
                .env("XDG_CONFIG_HOME", self.fixture.0.join("home/.config"));
            command
        }

        fn install(&self, dest: &Path) {
            let out = self
                .command(env!("CARGO_BIN_EXE_shine").as_ref(), ZSH.0)
                .args(["self", "install", "--dest"])
                .arg(dest)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }

        #[track_caller]
        fn run(&self, shell: &str, args: &[&str]) -> String {
            let out = self.command(&self.copy, shell).args(args).output().unwrap();
            assert!(out.status.success(), "{shell} {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        }

        fn completions(&self, profiles: &[Profile]) {
            for &(shell, script, _) in profiles {
                self.run(shell, &["completions", "install"]);
                let contents = fs::read_to_string(self.state.join("shell").join(script)).unwrap();
                if shell == ZSH.0 {
                    assert!(contents.contains("COMPLETE=zsh"));
                }
            }
        }

        fn with_source_command() -> Self {
            let install = Self::new();
            install.fixture.cache_stable_version("state");
            let preset = install.state.join("presets/shell/demo");
            fs::create_dir_all(&preset).unwrap();
            fs::write(preset.join("demo.sh"), "# fixture; never executed\n").unwrap();
            fs::write(
                preset.join("shine.toml"),
                "[[files]]\nsource = 'demo.sh'\ntarget = 'demo-run'\nneeds_source = true\n",
            )
            .unwrap();
            install.run(ZSH.0, &["trust", "grant", "shell/demo/demo-run", "--yes"]);
            install.run(ZSH.0, &["shell", "install", "demo/demo-run", "--yes"]);
            install.completions(&[ZSH, FISH]);
            install
        }

        fn uninstall(&self, shell: &str, remove: &[Profile], notice: Option<&str>) {
            let personal = self.state.join("shell/personal-script");
            fs::write(&personal, "# personal script\n").unwrap();
            let snapshot = || {
                ["state", "home", "tmp"].map(|dir| upgrade_tree_state(&self.fixture.0.join(dir)))
            };
            let before = snapshot();
            let copy_mtime = || fs::metadata(&self.copy).unwrap().modified().unwrap();
            let modified = copy_mtime();
            let preview = self.run(shell, &["self", "uninstall", "--dry-run"]);
            assert_eq!(snapshot(), before);
            assert_eq!(copy_mtime(), modified);
            assert_eq!(
                preview.contains("Last known installation"),
                !self.fixture.0.join("tools/shine").exists(),
                "{preview}"
            );
            let notices: Vec<_> = preview
                .lines()
                .filter(|line| line.starts_with("Retain ") && line.contains(" Shell script:"))
                .filter_map(|line| line.split_once(':').map(|(message, _)| message))
                .collect();
            assert_eq!(notices, notice.as_slice(), "{preview}");
            let removals: Vec<_> = preview
                .lines()
                .filter(|line| {
                    line.starts_with("Shell profile (") && line.ends_with("): would remove")
                })
                .collect();
            assert_eq!(removals.len(), remove.len(), "{preview}");
            for (_, name, _) in remove {
                let suffix = format!("/shell/{name}): would remove");
                assert!(
                    removals.iter().any(|line| line.ends_with(&suffix)),
                    "{preview}"
                );
            }
            self.run(shell, &["self", "uninstall", "--yes"]);
            assert!(!self.copy.exists());
            assert_eq!(fs::read_to_string(personal).unwrap(), "# personal script\n");
        }
    }

    fn check_removal(profiles: &[Profile], current: &str) {
        let install = Installation::new();
        install.completions(profiles);
        install.uninstall(current, profiles, None);
        assert_detached(&install, profiles);
        for (_, name, _) in profiles {
            assert!(!install.state.join("shell").join(name).exists());
        }
    }

    #[test]
    fn removes_previous_shell_script() {
        check_removal(&[ZSH], FISH.0);
        check_removal(&[FISH], ZSH.0);
        check_removal(&[POWERSHELL], ZSH.0);
    }

    #[test]
    fn removes_coexisting_scripts_once_each() {
        check_removal(&[ZSH, FISH, POWERSHELL], FISH.0);
    }

    #[test]
    fn old_fish_source_profile_is_owned_only_while_exact() {
        for edited in [false, true] {
            let install = Installation::new();
            install.fixture.cache_stable_version("state");
            let config = install.state.join("config.toml");
            let mut settings: toml::Table =
                toml::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
            settings.insert("external_shell_mode".into(), "live".into());
            fs::write(&config, toml::to_string(&settings).unwrap()).unwrap();
            let preset = install.state.join("presets/shell/demo");
            fs::create_dir_all(&preset).unwrap();
            fs::write(preset.join("demo.sh"), "# fixture\n").unwrap();
            fs::write(preset.join("shine.toml"),
                "[[files]]\nsource='demo.sh'\ntarget='demo-run'\nneeds_source=true\ntransforms=['template']\n").unwrap();
            install.run(
                ZSH.0,
                &[
                    "trust",
                    "grant",
                    "shell/demo/demo-run",
                    "--development",
                    "--yes",
                ],
            );
            install.run(ZSH.0, &["shell", "install", "demo/demo-run", "--yes"]);
            install.completions(&[FISH]);
            let path = install.state.join("shell/config.fish");
            assert!(
                fs::read_to_string(&path)
                    .unwrap()
                    .contains("__shell-render")
            );
            let bin = install.state.join("bin");
            let mut old = format!(
                "fish_add_path \"{0}\"\nfunction demo-run\n  source \"{0}/demo-run\" $argv\nend\n",
                bin.display()
            );
            if edited {
                old.push_str("# personal\n");
            }
            fs::write(&path, old).unwrap();
            if edited {
                check_preserved(&install, Some("Retain modified Shell script"));
            } else {
                install.uninstall(ZSH.0, &[ZSH, FISH], None);
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn bash_recognizes_only_unmodified_zsh_script_at_shared_path() {
        check_removal(&[ZSH], "/bin/bash");
        let install = Installation::new();
        install.completions(&[ZSH]);
        let path = install.state.join("shell/profile.sh");
        let edited = format!("{}# personal edit\n", fs::read_to_string(&path).unwrap());
        fs::write(&path, &edited).unwrap();
        install.uninstall("/bin/bash", &[], Some("Retain modified Shell script"));
        assert_eq!(fs::read_to_string(path).unwrap(), edited);
    }

    #[test]
    fn shell_removal_reviews_the_config_after_removing_a_proxy() {
        let install = Installation::with_source_command();
        install.run(
            ZSH.0,
            &["env", "proxy", "install", "echo", "--with", "TEST_KEY"],
        );
        install.run(ZSH.0, &["self", "uninstall", "--yes"]);
        for path in ["bin/echo", "shell-manifest.toml", "proxy-manifest.toml"] {
            assert!(!install.state.join(path).exists(), "{path}");
        }
        assert!(!install.copy.exists());
        let text = fs::read_to_string(install.state.join("config.toml")).unwrap();
        assert!(!text.contains("self_install_dest") && !text.contains("TEST_KEY"));
    }

    #[test]
    fn modified_noncurrent_script_keeps_shell_receipts() {
        let install = Installation::with_source_command();
        let script = install.state.join("shell/profile.sh");
        let original = fs::read_to_string(&script).unwrap();
        fs::write(&script, format!("{original}# personal edit\n")).unwrap();
        check_preserved(&install, Some("Retain modified Shell script"));
        assert_detached(&install, &[ZSH, FISH]);
    }

    #[test]
    fn linked_scripts_keep_shell_receipts() {
        use std::os::unix::fs::{MetadataExt, symlink};
        for hard_link in [false, true] {
            let install = Installation::with_source_command();
            let script = install.state.join("shell/profile.sh");
            let other = install.fixture.0.join("linked-original");
            let notice = if hard_link {
                fs::hard_link(&script, &other).unwrap();
                "Retain shared or unverifiable Shell script"
            } else {
                fs::rename(&script, &other).unwrap();
                symlink(&other, &script).unwrap();
                "Retain linked Shell script"
            };
            check_preserved(&install, Some(notice));
            assert_detached(&install, &[ZSH, FISH]);
            if hard_link {
                assert_eq!(
                    fs::metadata(script).unwrap().ino(),
                    fs::metadata(other).unwrap().ino()
                );
            } else {
                assert_eq!(fs::read_link(script).unwrap(), other);
            }
        }
    }

    fn assert_detached(install: &Installation, profiles: &[Profile]) {
        for (_, _, startup) in profiles {
            let path = install.fixture.0.join("home").join(startup);
            assert!(
                !fs::read_to_string(path)
                    .unwrap()
                    .contains("# >>> shine >>>")
            );
        }
    }

    fn check_preserved(install: &Installation, notice: Option<&str>) {
        let files = [
            "shell/profile.sh",
            "shell/config.fish",
            "shell-manifest.toml",
            "trust.toml",
        ];
        let read = || files.map(|path| fs::read(install.state.join(path)).unwrap());
        let before = read();
        install.uninstall(FISH.0, &[], notice);
        assert_eq!(read(), before);
    }

    #[test]
    fn surviving_copy_keeps_scripts_loaders_and_receipts() {
        let install = Installation::with_source_command();
        let other = install.fixture.0.join("tools/shine");
        fs::copy(&install.copy, &other).unwrap();
        let home = install.fixture.0.join("home");
        let loaders = || [ZSH, FISH].map(|(_, _, startup)| fs::read(home.join(startup)).unwrap());
        let before = loaders();
        check_preserved(&install, None);
        assert_eq!(loaders(), before);
        assert!(other.is_file());
    }

    #[test]
    fn stage46_final_uninstall_rechecks_earlier_domain_locks() {
        for (blocked, earlier) in [
            ("trust.lock", "sys-lifecycle.lock"),
            ("config-write.lock", "trust.lock"),
        ] {
            let install = Installation::new();
            let state = &install.state;
            if blocked == "config-write.lock" {
                // The receipt still owns the copy, but no settings rewrite is needed.
                fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
            }
            let blocker = fs::File::create(state.join(blocked)).unwrap();
            blocker.try_lock().unwrap();
            let probe = fs::File::create(state.join(earlier)).unwrap();
            let before = runtime_swap::files(state);
            let mut child = install
                .command(&install.copy, ZSH.0)
                .args(["self", "uninstall", "--yes"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            wait_for_uninstall_lock(&mut child, &probe, earlier, 10);
            let path = state.join("app-lifecycle.lock");
            fs::remove_file(&path).unwrap();
            let replacement = fs::File::create(&path).unwrap();
            replacement.try_lock().unwrap();
            drop(blocker);
            let out = child.wait_with_output().unwrap();
            assert!(!out.status.success() && install.copy.is_file(), "{out:?}");
            assert_stderr_contains(&out, "retry");
            assert_eq!(runtime_swap::files(state), before);
        }
    }

    #[test]
    fn rechecks_scripts_and_programs_after_waiting_for_locks() {
        enum Change {
            EditScript,
            PathCopy,
            RecordedCopy,
        }
        for change in [Change::EditScript, Change::PathCopy, Change::RecordedCopy] {
            let install = Installation::new();
            install.completions(&[ZSH]);
            let state = &install.state;
            let fixture = &install.fixture;
            let script = state.join("shell/profile.sh");
            let startup = fixture.0.join("home/.zshrc");
            let loader = fs::read(&startup).unwrap();
            // Hold a later lock and observe the previous one to synchronize after approval.
            let (block, observe) = match change {
                Change::PathCopy => (
                    fixture.0.join("tmp/shine-admin.lockfile"),
                    "self-install.lock",
                ),
                _ => (state.join("shell-lifecycle.lock"), "app-lifecycle.lock"),
            };
            let blocker = fs::File::options()
                .create(true)
                .append(true)
                .open(block)
                .unwrap();
            blocker.try_lock().unwrap();
            let probe = fs::File::open(state.join(observe)).unwrap();
            let mut child = install
                .command(&install.copy, FISH.0)
                .args(["self", "uninstall", "--yes"])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            wait_for_uninstall_lock(&mut child, &probe, observe, 20);
            match change {
                Change::EditScript => fs::write(&script, "# personal edit\n").unwrap(),
                Change::PathCopy => {
                    fs::copy(&install.copy, fixture.0.join("tools/shine")).unwrap();
                }
                Change::RecordedCopy => install.install(&fixture.0.join("second/shine")),
            }
            let contents = fs::read(&script).unwrap();
            let receipts = fs::read(state.join("self-installed.json")).unwrap();
            drop(blocker);
            let out = child.wait_with_output().unwrap();
            assert!(!out.status.success(), "{out:?}");
            let expected = match change {
                Change::EditScript => "differs from the generated script",
                Change::RecordedCopy => "configuration changed",
                Change::PathCopy => "shared Shell installation changed during review",
            };
            assert_stderr_contains(&out, expected);
            assert!(
                script.is_file(),
                "script removed during stale uninstall: {out:?}"
            );
            assert_eq!(fs::read(script).unwrap(), contents);
            assert_eq!(fs::read(startup).unwrap(), loader);
            assert_eq!(
                fs::read(state.join("self-installed.json")).unwrap(),
                receipts
            );
            assert!(install.copy.is_file());
            assert!(!state.join("shell-manifest.toml").exists());
            assert!(!state.join("shell-operation-journal.toml").exists());
        }
    }
}

#[cfg(windows)]
#[test]
fn f16_windows_self_uninstall_checks_config_links_before_cleanup_and_preserves_security() {
    let f = Fixture::new();
    // Only the uninstall subprocesses need a predictable account-wide task query.
    let tools = f.0.join("tools");
    fs::create_dir(&tools).unwrap();
    let build = Command::new("rustc")
        .args([
            "--edition",
            "2024",
            "tests/support/windows_service_query.rs",
            "-o",
        ])
        .arg(tools.join("powershell.exe"))
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let observed = f.0.join("queried");
    let uninstall = |flag: &str, query_error: bool, code| {
        let mut cmd = f.command();
        cmd.env("PATH", &tools)
            .env("SHINE_TEST_SERVICE_QUERY", &observed)
            .env_remove("SHINE_TEST_SERVICE_ERROR");
        if query_error {
            cmd.env("SHINE_TEST_SERVICE_ERROR", "1");
        }
        let output = cmd.args(["self", "uninstall", flag]).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        fs::remove_file(&observed).expect("uninstall must query the fixture service manager");
        output
    };
    let state = f.0.join("state");
    let copy = f.0.join("program/shine.exe");
    f.run_expect_code(&["self", "install", "--dest", copy.to_str().unwrap()], 0);
    let config = state.join("config.toml");
    let alias = state.join("alias");
    let marker = state.join("app-secret-fingerprint.key");
    fs::write(&marker, [7; 32]).unwrap();
    let original = fs::read_to_string(&config).unwrap() + "\n# personal\n";
    assert!(original.contains("self_install_dest"));
    fs::write(&config, &original).unwrap();
    fs::hard_link(&config, &alias).unwrap();
    let preview = uninstall("--dry-run", false, 0);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Cleanup blocked"));
    let failed = uninstall("--yes", false, 1);
    assert_stderr_contains(&failed, "hard link");
    assert_eq!(fs::read_to_string(&alias).unwrap(), original);
    assert_eq!(fs::read(&marker).unwrap(), [7; 32]);
    assert!(copy.exists() && state.join("self-installed.json").exists());

    fs::remove_file(alias).unwrap();
    let unavailable = uninstall("--yes", true, 1);
    assert_stderr_contains(&unavailable, "could not verify the legacy HTTP service");
    assert_eq!(fs::read_to_string(&config).unwrap(), original);
    assert_eq!(fs::read(&marker).unwrap(), [7; 32]);
    assert!(copy.exists() && state.join("self-installed.json").exists());

    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let security = |script: &str| {
        let output = Command::new(&powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env_remove("PSModulePath")
            .env("SHINE_TEST_CONFIG", &config)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    security(
        "$ErrorActionPreference='Stop'; $a=Get-Acl -LiteralPath $env:SHINE_TEST_CONFIG; $a.SetAccessRuleProtection($true,$true); Set-Acl -LiteralPath $env:SHINE_TEST_CONFIG -AclObject $a",
    );
    let query = "(Get-Acl -LiteralPath $env:SHINE_TEST_CONFIG).Sddl";
    let before = security(query);
    assert!(!before.is_empty());
    let stream = state.join("config.toml:personal");
    fs::write(&stream, b"stream").unwrap();
    uninstall("--yes", false, 0);
    let edited = fs::read_to_string(&config).unwrap();
    assert!(!edited.contains("self_install_dest") && edited.contains("# personal"));
    assert_eq!(security(query), before);
    assert_eq!(fs::read(stream).unwrap(), b"stream");
    assert!(!copy.exists() && !marker.exists() && !state.join("self-installed.json").exists());
}

#[cfg(unix)]
#[test]
fn self_uninstall_clears_only_the_user_destination_even_when_project_matches() {
    let fixture = Fixture::new();
    let path = uninstall_manager_path(&fixture);
    let state = fixture.0.join("state");
    let copy = state.join("program/shine");
    let project = fixture.0.join("project");
    let cwd = project.join("subdir");
    fs::create_dir_all(&cwd).unwrap();
    let initial = fixture.0.join("initial/subdir");
    fs::create_dir_all(&initial).unwrap();
    fs::write(
        fixture.0.join("initial/shine.config.toml"),
        "self_install_dest='elsewhere'\n",
    )
    .unwrap();
    let project_dir = std::cell::Cell::new(&initial);
    let run = |args: &[&str]| {
        let output = fixture
            .command()
            .current_dir(project_dir.get())
            .env("PATH", &path)
            .env("SHINE_CONFIG_DIR", "../../state")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["self", "install", "--dest", copy.to_str().unwrap()]);
    project_dir.set(&cwd);
    let global = state.join("config.toml");
    let local = project.join("shine.config.toml");
    let global_config = "# global\nschema_version=2\nself_install_dest='program/shine'\n";
    let other_dest = "self_install_dest='program/shine'\n# project\n";
    fs::write(&global, global_config).unwrap();
    fs::write(&local, other_dest).unwrap();
    let alias = project.join("program/shine");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&copy, &alias).unwrap();
    let preview = run(&["self", "uninstall", "--dry-run"]);
    let edits: Vec<_> = preview
        .lines()
        .filter_map(|line| line.strip_prefix("Clear the recorded self_install_dest in "))
        .collect();
    let expected = cwd.canonicalize().unwrap().join("../../state/config.toml");
    assert_eq!(edits, [expected.to_str().unwrap()], "{preview}");
    assert_eq!(fs::read_to_string(&local).unwrap(), other_dest);
    assert_eq!(fs::read_to_string(&global).unwrap(), global_config);

    // A distinct user-configured symlink is not the receipt-owned entry, even
    // when it resolves to the same executable.
    fs::write(
        &global,
        "schema_version=3\nself_install_dest='../project/program/shine'\n",
    )
    .unwrap();
    let preview = run(&["self", "uninstall", "--dry-run"]);
    assert!(!preview.contains("Clear the recorded self_install_dest"));
    fs::write(&global, global_config).unwrap();

    let matching = "self_install_dest='../state/program/shine'\n# project\n";
    fs::write(&local, matching).unwrap();
    let applied = run(&["self", "uninstall", "--yes"]);
    assert!(applied.contains("Clear the recorded self_install_dest"));
    assert_eq!(
        fs::read_to_string(&global).unwrap(),
        "# global\nschema_version=2\n"
    );
    assert_eq!(fs::read_to_string(&local).unwrap(), matching);
    assert_eq!(fs::read_link(&alias).unwrap(), copy);
    assert!(!copy.exists() && !state.join("self-installed.json").exists());
}

#[cfg(unix)]
#[test]
fn self_uninstall_preserves_linked_startup_file_and_cleans_owned_state() {
    let fixture = Fixture::new();
    let paths = uninstall_manager_path(&fixture);
    let home = fixture.0.join("home");
    let state = home.join(".shine");
    fs::create_dir_all(&state).unwrap();
    let personal = home.join("personal-zshrc");
    let link = home.join(".zshrc");
    fs::write(&personal, "# personal\n").unwrap();
    std::os::unix::fs::symlink(&personal, &link).unwrap();
    let key = state.join("app-secret-fingerprint.key");
    fs::write(&key, [7; 32]).unwrap();
    for flag in ["--dry-run", "--yes"] {
        let result = fixture
            .command()
            .env("SHINE_CONFIG_DIR", &state)
            .env("SHELL", "/bin/zsh")
            .env("PATH", &paths)
            .args(["self", "uninstall", flag])
            .output()
            .unwrap();
        if flag == "--dry-run" {
            assert!(result.status.success(), "{result:?}");
        } else {
            // The invoking test binary has no self-install receipt.
            assert_stderr_contains(&result, "managed cleanup complete");
        }
        assert_stdout_contains(&result, "Retain shared startup");
        assert_eq!(fs::read_link(&link).unwrap(), personal);
        assert_eq!(fs::read(&personal).unwrap(), b"# personal\n");
        assert_eq!(key.exists(), flag == "--dry-run");
    }
}

#[cfg(unix)]
#[test]
fn self_uninstall_hands_off_protected_program_before_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    // Root can unlink from a mode-0555 directory.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new();
    let paths = uninstall_manager_path(&fixture);
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("PATH", &paths)
            .args(args)
            .output()
            .unwrap()
    };
    let parent = fixture.0.join("protected bin");
    let copy = parent.join("shine");
    let install = run(&["self", "install", "--dest", copy.to_str().unwrap()]);
    assert!(install.status.success(), "{install:?}");
    let state = fixture.0.join("state");
    fs::write(state.join("app-secret-fingerprint.key"), [9; 32]).unwrap();
    let before = upgrade_tree_state(&state);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    let preview = run(&["self", "uninstall", "--dry-run"]);
    let apply = run(&["self", "uninstall", "--yes"]);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(preview.status.success(), "{preview:?}");
    assert!(!apply.status.success(), "{apply:?}");
    for result in [preview, apply] {
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            stdout.contains(&format!(
                "Manual removal required for protected program: {}",
                copy.display()
            )),
            "{result:?}"
        );
    }
    assert!(copy.is_file());
    assert_eq!(upgrade_tree_state(&state), before);
    fs::remove_file(&copy).unwrap();
    let retry = run(&["self", "uninstall", "--yes"]);
    assert!(retry.status.success(), "{retry:?}");
    assert!(!state.join("self-installed.json").exists());
    assert!(!state.join("app-secret-fingerprint.key").exists());
    assert!(
        !fs::read_to_string(state.join("config.toml"))
            .unwrap()
            .contains("self_install_dest")
    );
}

#[cfg(unix)]
#[test]
fn self_uninstall_keeps_restored_cache_files_through_both_inventory_checks() {
    for relative in [false, true] {
        let fixture = Fixture::new();
        let paths = uninstall_manager_path(&fixture);
        let project = fixture.0.join("shine.config.toml");
        fs::write(&project, "schema_version=3\npresets_dir='source'\n").unwrap();
        let cat = fixture.0.join("source/app/demo");
        fs::create_dir_all(&cat).unwrap();
        fs::write(
            cat.join("shine.toml"),
            "dest='~/demo'\n[[files]]\nsource='config'\n",
        )
        .unwrap();
        fs::write(cat.join("config"), "managed").unwrap();
        let installed = fixture.0.join("home/demo/config");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, "original").unwrap();
        let state = fixture.0.join("state");
        let config_dir = if relative {
            std::path::Path::new("state")
        } else {
            state.as_path()
        };
        let run = |args: &[&str]| {
            fixture
                .command()
                .env("PATH", &paths)
                .env("SHINE_CONFIG_DIR", config_dir)
                .env(
                    "SHINE_PRESETS",
                    if args.starts_with(&["app", "install"]) {
                        "source"
                    } else {
                        ""
                    },
                )
                .args(args)
                .output()
                .unwrap()
        };
        let copy = fixture.0.join("installed/shine");
        let result = run(&["self", "install", "--dest", copy.to_str().unwrap()]);
        assert!(result.status.success(), "{config_dir:?}: {result:?}");
        let result = run(&["app", "install", "demo", "--yes"]);
        assert!(result.status.success(), "{config_dir:?}: {result:?}");
        // Recreate an older receipt whose target and sibling backup are inside the cache.
        let root = state.join("presets/app");
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(root.join("other/extra"), "cache").unwrap();
        let restored = root.join("demo/config");
        fs::rename(installed.parent().unwrap(), restored.parent().unwrap()).unwrap();
        let receipt = state.join("app-manifest.toml");
        let text = fs::read_to_string(&receipt).unwrap();
        assert!(text.contains(installed.to_str().unwrap()));
        fs::write(
            &receipt,
            text.replace(installed.to_str().unwrap(), restored.to_str().unwrap()),
        )
        .unwrap();
        fs::write(&project, "schema_version=3\n").unwrap();
        let result = run(&["self", "uninstall", "--yes"]);
        assert_eq!(fs::read(&restored).unwrap(), b"original");
        assert!(!root.join("demo/config.shine.bak").exists());
        assert_eq!(fs::read(root.join("other/extra")).unwrap(), b"cache");
        assert!(!receipt.exists());
        assert!(
            result.status.success(),
            "{config_dir:?}, program remains={}: {result:?}",
            copy.exists()
        );
        assert!(!copy.exists() && !state.join("self-installed.json").exists());
    }
}

#[cfg(unix)]
#[test]
fn self_uninstall_reviews_owned_copy_and_stops_before_final_cleanup_on_conflict() {
    let fixture = Fixture::new();
    let paths = uninstall_manager_path(&fixture);
    let src = fixture.0.join("src");
    let cat = src.join("app/demo");
    fs::create_dir_all(&cat).unwrap();
    fs::write(fixture.0.join("shine.config.toml"), "schema_version=3\n").unwrap();
    fs::write(
        cat.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/demo'\n[[files]]\nsource='config'\n",
    )
    .unwrap();
    fs::write(cat.join("config"), "original").unwrap();
    let state = fixture.0.join("state");
    let run = |exe: &std::path::Path, args: &[&str]| {
        fixture
            .configure(Command::new(exe))
            .env("PATH", &paths)
            .env("SHINE_PRESETS", &src)
            .args(args)
            .output()
            .unwrap()
    };
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_shine"));
    let copy = fixture.0.join("installed/shine");
    let preview = run(source, &["self", "uninstall", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(!state.exists());
    let result = run(
        source,
        &["self", "install", "--dest", copy.to_str().unwrap()],
    );
    assert!(result.status.success(), "{result:?}");
    let result = run(&copy, &["app", "install", "demo", "--yes"]);
    assert!(result.status.success(), "{result:?}");
    let owned = fixture.0.join("home/demo/config");
    let legacy = fixture.0.join("home/legacy");
    fs::write(&legacy, "personal").unwrap();
    seed_legacy(&fixture, "old", "legacy");
    fs::write(&owned, "edit").unwrap();
    fs::write(state.join("tasks.toml"), "personal tasks").unwrap();
    let result = run(&copy, &["self", "uninstall", "--yes"]);
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(fs::read(&owned).unwrap(), b"edit");
    assert!(copy.is_file() && state.join("app-manifest.toml").is_file());
    fs::write(&owned, "original").unwrap();
    let preview = run(&copy, &["self", "uninstall", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    let denied = run(&copy, &["self", "uninstall"]);
    assert!(
        !denied.status.success() && owned.exists() && copy.exists(),
        "{denied:?}"
    );
    let result = run(&copy, &["self", "uninstall", "--yes"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(&legacy).unwrap(), b"personal");
    assert!(!fixture.0.join("home/legacy.shine.bak").exists());
    assert!(!owned.exists() && !copy.exists() && !state.join("self-installed.json").exists());
    assert_eq!(
        fs::read(state.join("tasks.toml")).unwrap(),
        b"personal tasks"
    );
    assert_eq!(fs::read(cat.join("config")).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn top_level_error_colors_follow_stderr_and_preserve_diagnostics() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
    let blocked = fixture.0.join("parent-file");
    fs::write(&blocked, "retain").unwrap();
    for chained in [false, true] {
        let mut baseline = None;
        for (terminal_stderr, no_color) in [(false, false), (true, false), (true, true)] {
            let mut command = fixture.command();
            if chained {
                command
                    .args(["self", "install", "--dest"])
                    .arg(blocked.join("shine"));
            } else {
                command.args(["--config-dir", "", "list"]);
            }
            command
                .env("RUST_BACKTRACE", "0")
                .env("RUST_LIB_BACKTRACE", "0");
            configure_color(&mut command, no_color, None);
            let (output, terminal) = output_with_terminal(command, !terminal_stderr);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let text = String::from_utf8_lossy(if terminal_stderr {
                &terminal
            } else {
                &output.stderr
            })
            .replace("\r\n", "\n");
            let plain = console::strip_ansi_codes(&text).into_owned();
            assert!(plain.starts_with("Error: "), "{plain}");
            assert_eq!(plain.contains("\nCaused by:\n"), chained, "{plain}");
            if terminal_stderr && !no_color {
                let first = text.lines().next().unwrap();
                assert!(first.contains("\x1b[31;1m"), "{text:?}");
                assert!(first.ends_with("\x1b[0m"), "{text:?}");
                if chained {
                    assert!(text.contains("\n\x1b[1mCaused by:\x1b[0m\n"), "{text:?}");
                    let details = text.split_once("Caused by:\x1b[0m\n").unwrap().1;
                    assert!(!details.contains("\x1b["), "{text:?}");
                }
            } else {
                assert!(!text.contains("\x1b["), "{text:?}");
            }
            if let Some(expected) = &baseline {
                assert_eq!(&plain, expected);
            } else {
                baseline = Some(plain);
            }
        }
    }
    assert_eq!(fs::read_to_string(blocked).unwrap(), "retain");
}

#[test]
#[cfg(target_os = "macos")]
fn sys_init_cli_reviews_trust_and_refreshes_without_executing_or_recording_items() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let presets = state.join("presets");
    let profile = presets.join("sys/macos/profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    fs::write(
        profile.parent().unwrap().join("shine.toml"),
        "version = 2\n",
    )
    .unwrap();
    let base = profile.join("base.pre.sh");
    fs::write(
        &base,
        "export INIT_VERSION=one\ntouch \"$HOME/should-not-run\"\n",
    )
    .unwrap();
    let project = fixture.0.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("shine.config.toml"), "presets_dir='missing'\n").unwrap();
    let cwd = std::cell::Cell::new(&fixture.0);
    let run = |args: &[&str]| {
        fixture
            .command()
            .current_dir(cwd.get())
            .env("SHELL", "/bin/zsh")
            .env("SHINE_PRESETS", &presets)
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let preview = run(&["sys", "refresh", "--dry-run"]);
    assert!(!preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("sys/profile/macos"));
    assert!(String::from_utf8_lossy(&preview.stdout).contains("sys_external_code_not_allowed"));
    assert!(
        String::from_utf8_lossy(&preview.stderr)
            .contains("external Sys preset code is not trusted")
    );
    let active = fixture.0.join("home/.shine/profile/macos-sys.pre.sh");
    assert!(!active.exists());
    let denied = run(&["sys", "refresh", "--yes"]);
    assert!(!denied.status.success(), "{denied:?}");
    assert!(!active.exists());
    let grant = run(&["trust", "grant", "sys/profile/macos", "--yes"]);
    assert!(grant.status.success(), "{grant:?}");
    assert!(run(&["sys", "refresh", "--dry-run"]).status.success());
    let applied = run(&["sys", "refresh", "--yes"]);
    assert!(applied.status.success(), "{applied:?}");
    assert!(String::from_utf8_lossy(&applied.stdout).contains("1 updated"));
    assert!(
        fs::read(&active)
            .unwrap()
            .ends_with(&fs::read(&base).unwrap())
    );
    let before = upgrade_tree_state(&fixture.0.join("home"));
    cwd.set(&project);
    let again = run(&["sys", "refresh", "--yes"]);
    assert!(again.status.success(), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stdout).contains("1 current"));
    assert_eq!(upgrade_tree_state(&fixture.0.join("home")), before);
    fs::write(&base, "export INIT_VERSION=two\n").unwrap();
    assert!(
        String::from_utf8(fs::read(&active).unwrap())
            .unwrap()
            .contains("one")
    );
    assert!(!run(&["sys", "refresh", "--yes"]).status.success());
    assert!(
        run(&["trust", "grant", "sys/profile/macos", "--yes"])
            .status
            .success()
    );
    assert!(run(&["sys", "refresh", "--yes"]).status.success());
    assert!(
        fs::read(&active)
            .unwrap()
            .ends_with(&fs::read(&base).unwrap())
    );
    assert!(!fixture.0.join("home/should-not-run").exists());
    assert!(!state.join("sys-manifest.toml").exists());
    use std::os::unix::fs::PermissionsExt;
    fs::write(&active, "private user configuration\n").unwrap();
    fs::set_permissions(&active, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        !run(&["sys", "refresh", "--force-profile", "--yes"])
            .status
            .success()
    );
    assert!(run(&["sys", "refresh", "--yes"]).status.success());
    assert!(
        fs::read(&active)
            .unwrap()
            .ends_with(&fs::read(&base).unwrap())
    );
    assert_eq!(
        fs::metadata(&active).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn sys_profile_trust_list_resolves_the_explicit_os_in_the_target() {
    let fixture = Fixture::new();
    let presets = fixture.0.join("state/presets");
    let profile = presets.join("sys/arch/profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(fixture.0.join("state/config.toml"), "schema_version = 3\n").unwrap();
    fs::write(
        profile.parent().unwrap().join("shine.toml"),
        "version = 2\n",
    )
    .unwrap();
    fs::write(profile.join("base.pre.sh"), "export BASE=arch\n").unwrap();
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("SHINE_PRESETS", &presets)
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let grant = run(&["trust", "grant", "sys/profile/arch", "--yes"]);
    assert!(grant.status.success(), "{grant:?}");
    let list = run(&["trust", "list"]);
    assert!(list.status.success(), "{list:?}");
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(
        stdout.contains("sys/profile/arch") && stdout.contains("current"),
        "{stdout}"
    );
    assert!(!stdout.contains("capability missing"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn completions_install_preserves_dotfile_symlinks_before_writing() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let tracked = fixture.0.join("tracked.zshrc");
    let startup = fixture.0.join("home/.zshrc");
    fs::write(&tracked, "# personal\n").unwrap();
    std::os::unix::fs::symlink(&tracked, &startup).unwrap();
    let output = fixture
        .command()
        .env("SHELL", "/bin/zsh")
        .args(["completions", "install"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("regular file"));
    assert_eq!(fs::read_link(startup).unwrap(), tracked);
    assert_eq!(fs::read(&tracked).unwrap(), b"# personal\n");
    assert!(!state.join("shell/profile.sh").exists());
}

#[cfg(unix)]
#[test]
fn shell_uninstall_preview_lists_both_completion_files_without_mutation() {
    let (fixture, state) = Fixture::with_empty_state();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("SHELL", "/bin/zsh")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["completions", "install"]).status.success());
    let before = upgrade_tree_state(&fixture.0);
    let preview = run(&["shell", "uninstall", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(
        text.contains("~/.zshrc") && text.contains("would remove shine entry"),
        "{text}"
    );
    assert!(
        text.contains("shell/profile.sh") && text.contains("): would remove"),
        "{text}"
    );
    assert_eq!(upgrade_tree_state(&fixture.0), before);
    for blocker in [
        state.join("shell/profile.sh.shine.rollback"),
        state.join("shell-operation-journal.toml"),
    ] {
        fs::write(&blocker, "existing file").unwrap();
        let before = upgrade_tree_state(&fixture.0);
        let preview = run(&["shell", "uninstall", "--dry-run"]);
        assert!(!preview.status.success(), "{preview:?}");
        assert!(!String::from_utf8_lossy(&preview.stdout).contains("would remove"));
        assert_eq!(upgrade_tree_state(&fixture.0), before);
        fs::remove_file(blocker).unwrap();
    }
    assert!(run(&["shell", "uninstall", "--yes"]).status.success());
    assert!(!state.join("shell/profile.sh").exists());
    assert!(
        !fs::read_to_string(fixture.0.join("home/.zshrc"))
            .unwrap()
            .contains("# >>> shine >>>")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn sys_init_blocked_preview_exits_with_the_ownership_reason() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let app = state.join("presets/app/demo");
    let sys = state.join("presets/sys/macos");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&sys).unwrap();
    fs::write(state.join("config.toml"), "schema_version = 3\n").unwrap();
    fs::write(sys.join("shine.toml"), "version = 2\n").unwrap();
    fs::write(app.join("shine.toml"), "dest='~/.shine/profile'\n[permissions]\nschema_version=1\n[[files]]\nsource='data'\ntarget='macos-sys.pre.sh'\n").unwrap();
    fs::write(app.join("data"), "App data\n").unwrap();
    let run = |args: &[&str]| {
        fixture
            .command()
            .env("SHELL", "/bin/zsh")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["app", "install", "demo", "--yes"]).status.success());
    let before = upgrade_tree_state(&fixture.0);
    let preview = run(&["sys", "refresh", "--dry-run"]);
    assert!(!preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("app_sys_file_ownership_conflict"));
    assert!(String::from_utf8_lossy(&preview.stderr).contains("App and Sys"));
    assert_eq!(upgrade_tree_state(&fixture.0), before);
}

#[cfg(unix)]
#[test]
fn self_uninstall_distinguishes_symlinks_from_surviving_programs() {
    use std::os::unix::fs::symlink;
    for survivor in [false, true] {
        let f = Fixture::new();
        uninstall_manager_path(&f);
        let tools = f.0.join("tools");
        let path = std::env::join_paths([tools.clone(), "/usr/bin".into(), "/bin".into()]).unwrap();
        let home = f.0.join("home");
        let state = f.0.join("state");
        let exe = f.0.join("installed/shine");
        let run = |binary: &std::path::Path, args: &[&str]| {
            let out = f
                .configure(Command::new(binary))
                .env("SHELL", "/bin/zsh")
                .env("PATH", &path)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        run(
            std::path::Path::new(env!("CARGO_BIN_EXE_shine")),
            &["self", "install", "--dest", exe.to_str().unwrap()],
        );
        for os in ["macos", "ubuntu", "arch"] {
            let preset = state.join("presets/sys").join(os);
            fs::create_dir_all(&preset).unwrap();
            fs::write(preset.join("shine.toml"), "version = 2\n").unwrap();
        }
        run(&exe, &["sys", "refresh", "--yes"]);
        let login = home.join(".zprofile");
        let personal = "export USER_SETTING=1\n";
        if cfg!(target_os = "macos") {
            assert!(!login.exists());
            fs::write(&login, personal).unwrap();
            fs::write(
                state.join("presets/sys/macos/shine.toml"),
                r#"version = 2
[[items]]
id = "tool"
label = "Tool"
permissions = { schema_version = 1 }
detect = { kind = "path", path = "$HOME/.zprofile" }
install = { kind = "package", provider = "homebrew", package = "tool" }
[[items.shell]]
shells = ["zsh"]
phase = "login"
env = { LOGIN_TOOL = "1" }
"#,
            )
            .unwrap();
            let preview = run(&exe, &["sys", "bootstrap", "tool", "--dry-run"]);
            assert!(
                preview.contains("~/.zprofile") && preview.contains("~/.zshrc"),
                "{preview}"
            );
            assert_eq!(fs::read_to_string(&login).unwrap(), personal);
            run(&exe, &["sys", "bootstrap", "tool", "--yes"]);
            assert!(
                fs::read_to_string(&login)
                    .unwrap()
                    .contains("sys login >>>")
            );
        }
        run(&exe, &["completions", "install"]);
        let managed = state.join("shell/profile.sh");
        let original_script = fs::read(&managed).unwrap();
        let alias = tools.join("shine");
        if survivor {
            fs::hard_link(&exe, &alias).unwrap();
            let blocked = f
                .configure(Command::new(&exe))
                .env("PATH", &path)
                .args(["self", "uninstall", "--yes"])
                .output()
                .unwrap();
            assert!(!blocked.status.success() && exe.is_file() && alias.is_file());
            assert_eq!(fs::read(&managed).unwrap(), original_script);
            fs::remove_file(&alias).unwrap();
            // Discovery must not run the other program, even to ask for its version.
            fs::write(&alias, "#!/bin/sh\ntouch \"$HOME/executed\"\n").unwrap();
            fs::set_permissions(&alias, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        } else {
            symlink(&exe, &alias).unwrap();
        }
        let rc = home.join(".bashrc");
        let original = "before\r\n# >>> shine >>>\r\nsource \"$HOME/other/shell/profile.sh\"\r\n# <<< shine <<<\r\nafter\r\n";
        fs::write(&rc, original).unwrap();
        let zsh = home.join(".zshrc");
        let before = fs::read(&zsh).unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("sys pre >>>"));
        let preview = run(&exe, &["self", "uninstall", "--dry-run"]);
        assert_eq!(
            preview.contains("Last known installation"),
            !survivor,
            "{preview}"
        );
        assert!(preview.contains("Known program (remove)"), "{preview}");
        assert_eq!(fs::read(&zsh).unwrap(), before);
        assert_eq!(fs::read_to_string(&rc).unwrap(), original);
        run(&exe, &["self", "uninstall", "--yes"]);
        assert!(!exe.exists());
        if cfg!(target_os = "macos") {
            let content = fs::read_to_string(&login).unwrap();
            assert_eq!(content.contains("sys login >>>"), survivor);
            assert!(content.starts_with(personal));
        }
        if cfg!(target_os = "macos") {
            assert_eq!(
                home.join(".shine/profile/macos-sys.owner.json").exists(),
                survivor
            );
            assert_eq!(
                home.join(".shine/profile/macos-sys.login.sh").exists(),
                survivor
            );
        }
        if survivor {
            assert!(alias.is_file() && !home.join("executed").exists());
            assert_eq!(fs::read(&managed).unwrap(), original_script);
            assert_eq!(fs::read(&zsh).unwrap(), before);
            assert_eq!(fs::read_to_string(&rc).unwrap(), original);
        } else {
            assert!(!managed.exists());
            assert!(!fs::read_to_string(&zsh).unwrap().contains("# >>> shine"));
            assert_eq!(fs::read_to_string(&rc).unwrap(), "before\r\nafter\r\n");
        }
    }
}

#[test]
fn f13_init_only_creates_the_project_env_table_and_keeps_an_existing_sidecar() {
    let f = Fixture::new();
    let sidecar = f.0.join("shine.env.toml");
    let original = "# keep\nMARK='local'\n";
    fs::write(&sidecar, original).unwrap();
    let out = f.run_expect_code(&["init", "--yes"], 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("shine.env.toml") && !text.contains("presets_dir"),
        "{out:?}"
    );
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), original);
    assert_eq!(
        fs::read_to_string(f.0.join("shine.config.toml")).unwrap(),
        "[env]\n"
    );
    assert!(f.0.join("state/config-write.lock").is_file());
    assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 1);
    assert!(!f.0.join(".shine.config.toml.shine.lock").exists());
    assert_eq!(
        f.run_expect_code(&["env", "get", "MARK"], 0).stdout,
        b"local\n"
    );
}

#[test]
fn f13_project_install_and_upgrade_use_user_app_root_and_shell_mode() {
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    let project = f.0.join("shine.config.toml");
    let legacy = "presets_dir='missing'\nexternal_shell_mode='live'\napp_default_dest_root='wrong'\nself_install_dest='wrong/shine'\n";
    fs::write(&project, legacy).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\napp_default_dest_root='apps'\nexternal_shell_mode='snapshot'\n",
    )
    .unwrap();
    let source = state.join("presets");
    let app = source.join("app/demo");
    let shell = source.join("shell/tools");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&shell).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    fs::write(
        shell.join("shine.toml"),
        format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\n"),
    )
    .unwrap();
    for (op, version) in [("install", "v1"), ("upgrade", "v2")] {
        fs::write(app.join("settings"), version).unwrap();
        fs::write(shell.join(script), format!("# {version}\n")).unwrap();
        f.run_expect_code(&["trust", "grant", "shell/tools/tool", "--yes"], 0);
        f.run_expect_code(&[op, "app/demo", "--yes"], 0);
        f.run_expect_code(&[op, "shell/tools/tool", "--yes"], 0);
        assert_eq!(
            fs::read_to_string(state.join("apps/demo/settings")).unwrap(),
            version
        );
        assert_eq!(
            fs::read_to_string(state.join("installed/shell/tools").join(script)).unwrap(),
            format!("# {version}\n")
        );
        assert!(!f.0.join("wrong").exists());
        assert_eq!(fs::read_to_string(&project).unwrap(), legacy);
    }
}

#[test]
fn f14_unattended_identity_review_precedes_decryption_and_broker_start() {
    let f = Fixture::with_cached_version();
    let file = f.0.join("state/config.toml");
    let project = f.0.join("shine.config.toml");
    for (user, old) in [
        ("age_identity='id'", ""),
        ("age_identities=['id']", ""),
        ("", "age_identities=[]"),
        ("", "age_identity='OLD_CANARY'"),
        ("", "age_identities=42"),
    ] {
        let settings =
            format!("schema_version=3\n{user}\n[env]\nCIPHER='age:YQ=='\nHYBRID='hybrid:bad'\n");
        fs::write(&file, &settings).unwrap();
        fs::write(&project, old).unwrap();
        for args in [
            &["env", "secret", "decrypt", "CIPHER"][..],
            &["env", "secret", "decrypt", "HYBRID"],
            &["ssh", "--secret-broker", "fixture.invalid"],
        ] {
            let out = f
                .command()
                .env("PATH", f.0.join("tmp"))
                .args(args)
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
            let diagnostic = String::from_utf8_lossy(&out.stderr);
            assert!(
                diagnostic.contains("absolute user path") && !diagnostic.contains("OLD_CANARY"),
                "{args:?} {out:?}"
            );
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), settings);
        assert_eq!(fs::read_to_string(&project).unwrap(), old);
        assert!(!f.0.join("state/run/ssh").exists());
    }
}

#[cfg(unix)]
#[test]
fn f08_age_reads_the_same_runtime_identities_from_two_projects() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    let tools = f.0.join("tmp");
    let log = f.0.join("calls");
    let age = tools.join("age");
    fs::write(
        &age,
        r#"#!/bin/sh
echo "$1" >> "$LOG"
if [ "$1" = --version ]; then echo v1.3.0; exit; fi
[ "$1" = -d ] || exit 10
shift
for name in $EXPECTED; do
    [ "$1" = -i ] && [ "$2" = "$SHINE_CONFIG_DIR/$name" ] || exit 11
    IFS= read -r marker < "$2" && [ "$marker" = "runtime-$name" ] || exit 12
    shift 2
done
[ "$#" = 1 ] && [ -f "$1" ] || exit 13
printf decrypted
"#,
    )
    .unwrap();
    fs::set_permissions(age, fs::Permissions::from_mode(0o700)).unwrap();
    for dir in ["state", "project-a", "project-b"] {
        let root = f.0.join(dir);
        fs::create_dir_all(root.join("age")).unwrap();
        for name in ["first", "second", "age/identity.txt"] {
            let marker = if dir == "state" { "runtime" } else { dir };
            fs::write(root.join(name), format!("{marker}-{name}\n")).unwrap();
        }
    }
    for dir in ["project-a", "project-b"] {
        let cwd = f.0.join(dir);
        fs::write(cwd.join("shine.config.toml"), "[env]\n").unwrap();
        fs::write(cwd.join("missing"), "decoy").unwrap();
        for (settings, expected, review) in [
            ("age_identity='first'", "first", true),
            ("age_identities=['second','first']", "second first", true),
            (
                "age_identity=' first '\nage_identities=['','second','first']",
                "first second",
                true,
            ),
            (
                "age_identity=' '\nage_identities=['']",
                "age/identity.txt",
                false,
            ),
            ("age_identities=['first','missing']", "", true),
        ] {
            let user = format!("schema_version=3\n{settings}\n[env]\nK='age:YQ=='\n");
            fs::write(state.join("config.toml"), &user).unwrap();
            let mut cmd = f.command();
            cmd.current_dir(&cwd)
                .env("PATH", &tools)
                .env("LOG", &log)
                .env("EXPECTED", expected)
                .args(["env", "secret", "decrypt", "K"]);
            let mut answered = false;
            let (status, text, _) = run_terminal_review(cmd, false, |text| {
                if !answered && text.contains("Use these identities") {
                    assert!(!log.exists());
                    answered = true;
                    return Some(b"yes\n");
                }
                None
            });
            assert_eq!(answered, review, "{text}");
            assert_eq!(status.success(), !expected.is_empty(), "{text}");
            if expected.is_empty() {
                assert!(
                    text.contains("identity file not found") && !log.exists(),
                    "{text}"
                );
            } else {
                assert!(text.ends_with("decrypted"), "{text}");
                assert_eq!(fs::read_to_string(&log).unwrap(), "--version\n-d\n");
                fs::remove_file(&log).unwrap();
            }
            assert_eq!(fs::read_to_string(state.join("config.toml")).unwrap(), user);
        }
    }
}

#[cfg(unix)]
#[test]
fn f08_review_rechecks_appearance_and_removal_of_the_runtime_default() {
    use std::os::unix::fs::PermissionsExt;
    for existed in [false, true] {
        let f = Fixture::with_cached_version();
        let state = f.0.join("state");
        fs::create_dir(state.join("age")).unwrap();
        let default = state.join("age/identity.txt");
        if existed {
            fs::write(&default, "before").unwrap();
        }
        fs::write(
            state.join("config.toml"),
            "schema_version=3\n[env]\nONE_SECRET='YQ=='\nTWO_SECRET='age:YQ=='\n",
        )
        .unwrap();
        fs::write(
            f.0.join("shine.config.toml"),
            "age_identity='old-project-key'\n",
        )
        .unwrap();
        let calls = f.0.join("calls");
        for name in ["gpg", "age", "target"] {
            let path = f.0.join("tmp").join(name);
            fs::write(&path, "#!/bin/sh\n: > \"$CALLS\"\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut cmd = f.command();
        cmd.env("PATH", f.0.join("tmp")).env("CALLS", &calls).args([
            "env",
            "run",
            "--no-workspace",
            "--with",
            "ONE",
            "--with",
            "TWO",
            "--",
            "target",
        ]);
        let mut answered = false;
        let (status, text, _) = run_terminal_review(cmd, false, |text| {
            if !answered && text.contains("Use these identities") {
                assert_eq!(text.contains(default.to_str().unwrap()), existed);
                if existed {
                    fs::remove_file(&default).unwrap();
                } else {
                    fs::write(&default, "after").unwrap();
                }
                answered = true;
                return Some(b"yes\n");
            }
            None
        });
        assert!(
            answered
                && !status.success()
                && text.contains("identities changed during confirmation")
                && !calls.exists(),
            "{text}"
        );
    }
}

#[cfg(unix)]
#[test]
fn f14_review_binds_runtime_paths_once_before_tools_and_never_prompts_a_proxy() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let state = f.0.join("state");
    let project = f.0.join("shine.config.toml");
    let tools = f.0.join("tmp");
    let calls = f.0.join("calls");
    let file = state.join("config.toml");
    fs::create_dir_all(&state).unwrap();
    for name in ["first", "second"] {
        fs::write(state.join(name), "synthetic user\n").unwrap();
        fs::write(f.0.join(name), "cwd decoy\n").unwrap();
    }
    for (name, body) in [
        (
            "age",
            r#"if [ "$1" = --version ]; then echo v1.3.0; exit; fi
[ "$1" = -d ] && [ "$2" = -i ] && [ "$3" = "$SHINE_CONFIG_DIR/first" ] &&
[ "$4" = -i ] && [ "$5" = "$SHINE_CONFIG_DIR/second" ] && [ "$#" = 6 ] || exit 4
printf synthetic"#,
        ),
        ("gpg", "printf synthetic"),
        ("target", "exit 0"),
    ] {
        let path = tools.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\necho {name} >> \"$LOG\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let command = |args: &[&str]| {
        let mut cmd = f.command();
        cmd.env("PATH", &tools).env("LOG", &calls).args(args);
        cmd
    };
    let base = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['ONE','TWO']\n[env]\nONE_SECRET='YQ=='\nTWO_SECRET='age:YQ=='\nTHREE_SECRET='age:Yg=='\n";
    let relative = format!("age_identity='first'\nage_identities=['second','first']\n{base}");
    let absolute = format!(
        "age_identities={}\n",
        toml::Value::try_from([state.join("first"), state.join("second")]).unwrap()
    );
    let explicit = format!("{absolute}{base}");
    let run = [
        "env",
        "run",
        "--no-workspace",
        "--with",
        "ONE",
        "--with",
        "TWO",
        "--with",
        "THREE",
        "--",
        "target",
    ];
    let target = tools.join("target");
    let proxy = [
        "env",
        "proxy",
        "exec",
        "--target",
        target.to_str().unwrap(),
        "demo",
    ];
    let prompt = "Use these identities for this invocation?";
    for (user, legacy) in [
        (&relative, ""),
        (&explicit, "age_identities=[]"),
        (&explicit, "age_identity='OLD_CANARY'"),
    ] {
        fs::write(&file, user).unwrap();
        fs::write(&project, legacy).unwrap();
        for args in [
            &run[..],
            &[
                "ssh",
                "--secret-broker",
                "--with-secret",
                "ONE",
                "fixture.invalid",
            ],
            &[
                "ssh",
                "--with-secret",
                "ONE",
                "--with-secret",
                "TWO",
                "fixture.invalid",
            ],
        ] {
            let out = command(args).output().unwrap();
            assert!(!out.status.success() && !calls.exists(), "{out:?}");
        }
        let (status, text, _) = run_terminal_review(command(&proxy), false, |_| None);
        assert!(
            !status.success() && !text.contains(prompt) && !calls.exists(),
            "{text}"
        );
        for approve in [false, true] {
            let mut seen = false;
            let (status, text, _) = run_terminal_review(command(&run), false, |text| {
                if !seen && text.contains(prompt) {
                    seen = true;
                    assert!(!calls.exists());
                    return Some(if approve { b"yes\n" } else { b"\n" });
                }
                None
            });
            assert!(seen && status.success() == approve, "{text}");
            assert_eq!(text.matches(prompt).count(), 1, "{text}");
            for name in ["first", "second"] {
                assert!(text.contains(state.join(name).to_str().unwrap()), "{text}");
            }
            assert!(
                !text.contains("OLD_CANARY") && !text.contains("synthetic"),
                "{text}"
            );
            if approve {
                assert_eq!(
                    fs::read_to_string(&calls).unwrap(),
                    "gpg\nage\nage\nage\nage\ntarget\n"
                );
                fs::remove_file(&calls).unwrap();
            }
            assert!(!calls.exists());
        }
        assert!(!command(&run).output().unwrap().status.success());
        assert!(!calls.exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), *user);
        assert_eq!(fs::read_to_string(&project).unwrap(), legacy);
    }
    // A review cannot survive a configuration edit during the prompt.
    fs::write(&file, &relative).unwrap();
    fs::write(&project, "").unwrap();
    let mut changed = false;
    let (status, text, _) = run_terminal_review(command(&run), false, |text| {
        if !changed && text.contains(prompt) {
            fs::write(&file, &explicit).unwrap();
            changed = true;
            return Some(b"yes\n");
        }
        None
    });
    assert!(
        changed && !status.success() && !calls.exists() && text.contains("configuration changed"),
        "{text}"
    );
    for old in ["", &absolute] {
        fs::write(&project, old).unwrap();
        let out = command(&run).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    }

    // A complete bound launcher must reject a pending review even on a PTY.
    // The mixed batch would otherwise release the GPG value first.
    fs::remove_file(&calls).unwrap();
    fs::write(&file, &relative).unwrap();
    fs::write(&project, "").unwrap();
    let install = command(&[
        "env", "proxy", "install", "target", "--with", "ONE", "--with", "TWO",
    ])
    .output()
    .unwrap();
    assert!(install.status.success(), "{install:?}");
    let bound = [
        "--config-dir",
        state.to_str().unwrap(),
        "env",
        "proxy",
        "__launch",
        "--",
        "target",
    ];
    let installed = fs::read_to_string(&file).unwrap();
    let reviewed = installed.replace(
        "age_identity='first'\nage_identities=['second','first']\n",
        &absolute,
    );
    for (user, local) in [(&installed, ""), (&reviewed, "age_identities=[]")] {
        fs::write(&file, user).unwrap();
        fs::write(&project, local).unwrap();
        let (status, text, _) = run_terminal_review(command(&bound), false, |_| None);
        assert!(
            !status.success()
                && text.contains("cannot confirm age identities")
                && !text.contains(prompt)
                && !calls.exists(),
            "{text}"
        );
    }
    fs::write(&project, "").unwrap();
    let out = command(&bound).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        fs::read_to_string(&calls).unwrap(),
        "age\ngpg\nage\nage\ntarget\n"
    );
}

#[cfg(unix)]
#[test]
fn f14_identity_list_shows_only_user_paths_and_rejects_piped_approval() {
    use std::io::Write;
    let (f, state) = Fixture::with_empty_state();
    let name = "identity\nFORGED=path";
    fs::write(
        state.join(name),
        "# recipient: age1user\nAGE-PLUGIN-PHONE-1EXAMPLE\n",
    )
    .unwrap();
    fs::write(
        f.0.join(name),
        "# recipient: age1decoy\nAGE-PLUGIN-PHONE-1EXAMPLE\n",
    )
    .unwrap();
    let original = format!(
        "schema_version=3\nage_identity={}\n",
        toml::Value::String(name.into())
    );
    fs::write(state.join("config.toml"), &original).unwrap();
    fs::write(f.0.join("shine.config.toml"), "age_identity='OLD_CANARY'").unwrap();
    let mut cmd = f.command();
    cmd.env("PATH", f.0.join("tmp"))
        .args(["env", "secret", "identity", "list"]);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"yes\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let mut seen = false;
    let (status, text, _) = run_terminal_review(cmd, false, |text| {
        if !seen && text.contains("Use these identities") {
            seen = true;
            return Some(b"y\n");
        }
        None
    });
    assert!(
        status.success() && seen && text.contains("age1user"),
        "{text}"
    );
    assert!(
        text.contains("identity\\nFORGED=path")
            && !text.contains("\nFORGED")
            && !text.contains("OLD_CANARY")
            && !text.contains("decoy"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(state.join("config.toml")).unwrap(),
        original
    );
}

#[cfg(unix)]
#[test]
fn stage3_execution_rechecks_initially_absent_project_after_identity_review() {
    for listing in [true, false] {
        let f = Fixture::with_cached_version();
        fs::write(
            f.0.join("state/config.toml"),
            "schema_version=3\nage_identity='id'\n[env]\nK='age:YQ=='\n",
        )
        .unwrap();
        fs::write(
            f.0.join("state/id"),
            "# recipient: age1user\nAGE-PLUGIN-PHONE-1EXAMPLE\n",
        )
        .unwrap();
        let mut cmd = f.command();
        cmd.env("PATH", f.0.join("tmp")).args(["env", "secret"]);
        cmd.args(if listing {
            ["identity", "list"]
        } else {
            ["decrypt", "K"]
        });
        let mut answered = false;
        let (status, text, _) = run_terminal_review(cmd, false, |output| {
            if !answered && output.contains("Use these identities") {
                fs::write(f.0.join("shine.config.toml"), "age_identities=[]").unwrap();
                answered = true;
                return Some(b"yes\n");
            }
            None
        });
        assert!(answered && status.success() == listing, "{text}");
        assert!(
            if listing {
                text.contains("age1user")
            } else {
                text.contains("project changed")
            },
            "{text}"
        );
    }
}

#[cfg(unix)]
#[test]
fn stage3_workspace_cache_cannot_skip_or_retry_cancelled_identity_review() {
    use std::os::unix::fs::PermissionsExt;
    for age_source in [true, false] {
        let f = Fixture::with_cached_version();
        let tools = f.0.join("tmp");
        let log = f.0.join("calls");
        for name in ["age", "gpg", "target"] {
            let path = tools.join(name);
            fs::write(
                &path,
                format!(
                    r#"#!/bin/sh
echo {name} >> "$LOG"
if [ "$1" = --version ]; then echo v1.3.0; exit; fi
if [ "$1" = --encrypt ]; then /bin/cat >/dev/null || exit 1; fi
printf "version=1\n[values]\nTOKEN='synthetic'\n"
"#
                ),
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(f.0.join("shine.workspace.toml"),"version=2\n[env]\nfiles=['values.toml']\n[env.encryption]\nbackend='gpg'\ngpg_recipients=['test']\n").unwrap();
        let source = if age_source { "age:YQ==" } else { "YQ==" };
        fs::write(
            f.0.join("values.toml"),
            format!("version=1\n[secret]\nTOKEN=true\n[payload]\ndata='{source}'\n"),
        )
        .unwrap();
        fs::create_dir_all(f.0.join("state/age")).unwrap();
        fs::write(f.0.join("state/age/identity.txt"), "synthetic").unwrap();
        let user = f.0.join("state/config.toml");
        fs::write(&user, "schema_version=3\n").unwrap();
        let run = || {
            let mut cmd = f.command();
            cmd.env("PATH", &tools)
                .env("LOG", &log)
                .env_remove("SUDO_USER")
                .env("XDG_CACHE_HOME", f.0.join("cache"))
                .args(["env", "run", "--mode", "test", "--", "target"]);
            cmd
        };
        let warm = run().output().unwrap();
        assert!(warm.status.success() && warm.stderr.is_empty(), "{warm:?}");
        let root = f.0.canonicalize().unwrap();
        let id = shine_core::digest::sha256_hex(root.as_os_str().as_encoded_bytes());
        let base = if cfg!(target_os = "macos") {
            "home/Library/Caches"
        } else {
            "cache"
        };
        let cache =
            f.0.join(base)
                .join("shine/projects")
                .join(id)
                .join("env-test.toml");
        if !age_source {
            // Retain the actual cache key, but make the cache itself require age.
            let mut doc: toml::Value =
                toml::from_str(&fs::read_to_string(&cache).unwrap()).unwrap();
            doc["modes"]["test"]["data"] = "age:YQ==".into();
            fs::write(&cache, toml::to_string(&doc).unwrap()).unwrap();
        }
        let before = fs::read(&cache).unwrap();
        fs::remove_file(&log).unwrap();
        fs::write(user, "schema_version=3\nage_identity='relative'\n").unwrap();
        let mut replied = false;
        let (status, text, _) = run_terminal_review(run(), false, |output| {
            if !replied && output.contains("Use these identities") {
                replied = true;
                return Some(b"n\n");
            }
            None
        });
        assert!(
            replied
                && !status.success()
                && text.contains("confirmation cancelled")
                && !log.exists(),
            "{text}"
        );
        assert_eq!(text.matches("Use these identities").count(), 1);
        assert_eq!(fs::read(cache).unwrap(), before);
    }
}

#[test]
fn stage37_shared_helper_cannot_use_yes_as_code_consent() {
    for action in ["install", "upgrade"] {
        let f = Fixture::with_cached_version();
        let state = f.0.join("state");
        let category = state.join("presets/shell/tools");
        fs::create_dir_all(&category).unwrap();
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        fs::write(
            category.join("shine.toml"),
            format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\n"),
        )
        .unwrap();
        fs::write(category.join(script), "# fixture\n").unwrap();
        fs::write(category.join("helper.data"), "old").unwrap();
        let grant = ["trust", "grant", "shell/tools/tool", "--yes"];
        f.run_expect_code(&grant, 0);
        f.run_expect_code(&["install", "shell/tools/tool", "--yes"], 0);
        let receipt = state.join("shell-manifest.toml");
        let before = fs::read(&receipt).unwrap();
        let installed = state.join("installed/shell/tools/helper.data");
        fs::write(category.join("helper.data"), "changed").unwrap();
        let args = [action, "shell/tools/tool", "--yes"];
        let blocked = f.run_no_color(&args);
        assert!(!blocked.status.success(), "{action}: {blocked:?}");
        assert_stderr_contains(&blocked, "shell/tools/tool");
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert_eq!(fs::read(&installed).unwrap(), b"old");
        f.run_expect_code(&grant, 0);
        f.run_expect_code(&args, 0);
        assert_eq!(fs::read(&installed).unwrap(), b"changed");
        let noop = f.run_expect_code(&["upgrade", "shell/tools/tool", "--yes"], 0);
        assert_stdout_contains(&noop, "Nothing to upgrade.");
    }
}

fn grant_shell_pair(f: &Fixture) {
    for name in ["a", "b"] {
        f.run_expect_code(
            &["trust", "grant", &format!("shell/tools/{name}"), "--yes"],
            0,
        );
    }
}

fn shell_pair_fixture() -> Fixture {
    let f = Fixture::with_cached_version();
    let state = f.0.join("state");
    let category = state.join("presets/shell/tools");
    fs::create_dir_all(&category).unwrap();
    let ext = if cfg!(windows) { "ps1" } else { "sh" };
    let mut metadata = String::from("metadata_schema_version=2\n");
    for name in ["a", "b"] {
        fs::write(
            category.join(format!("{name}.{ext}")),
            format!("# {name}\n"),
        )
        .unwrap();
        metadata.push_str(&format!(
            "[[files]]\nsource='{name}.{ext}'\ntarget='{name}'\n"
        ));
    }
    fs::write(category.join("shine.toml"), metadata).unwrap();
    f
}

fn installed_shell_pair() -> Fixture {
    let f = shell_pair_fixture();
    grant_shell_pair(&f);
    f.run_expect_code(&["install", "shell/tools", "--yes"], 0);
    f
}

#[test]
fn stage37_cli_retries_partial_snapshot_receipts_before_declaring_convergence() {
    use shine_core::runtime::ShellManifest;
    let f = installed_shell_pair();
    let state = f.0.join("state");
    let category = state.join("presets/shell/tools");
    let ext = if cfg!(windows) { "ps1" } else { "sh" };
    let path = state.join("shell-manifest.toml");
    let read = || toml::from_str::<ShellManifest>(&fs::read_to_string(&path).unwrap()).unwrap();
    let original = read();
    fs::write(category.join(format!("b.{ext}")), "# changed\n").unwrap();
    fs::write(category.join("helper.data"), "changed").unwrap();
    grant_shell_pair(&f);
    let args = ["upgrade", "shell/tools", "--yes"];
    f.run_expect_code(&args, 0);
    let complete = read();
    let mut partial = complete.clone();
    *partial
        .entries
        .iter_mut()
        .find(|e| e.command == "b")
        .unwrap() = original
        .entries
        .into_iter()
        .find(|e| e.command == "b")
        .unwrap();
    assert_ne!(complete, partial);
    fs::write(&path, toml::to_string(&partial).unwrap()).unwrap();
    let retry = f.run_expect_code(&args, 0);
    assert!(
        !String::from_utf8_lossy(&retry.stdout).contains("Nothing to upgrade."),
        "{retry:?}"
    );
    assert_eq!(read(), complete);
    let noop = f.run_expect_code(&args, 0);
    assert_stdout_contains(&noop, "Nothing to upgrade.");
}

#[test]
fn stage38_cli_snapshot_sibling_without_receipt_requires_review_and_keeps_its_files() {
    use shine_core::runtime::ShellManifest;
    let f = installed_shell_pair();
    let state = f.0.join("state");
    let path = state.join("shell-manifest.toml");
    let read = || toml::from_str::<ShellManifest>(&fs::read_to_string(&path).unwrap()).unwrap();
    let mut mixed = read();
    mixed.entries.retain(|e| e.command == "a");
    fs::write(&path, toml::to_string(&mixed).unwrap()).unwrap();
    let installed = state.join("installed/shell/tools");
    #[cfg(unix)]
    let launcher = || fs::read_link(state.join("bin/b")).unwrap();
    #[cfg(windows)]
    let launcher =
        || ["b.ps1", "b.cmd"].map(|name| fs::read(state.join("bin").join(name)).unwrap());
    let before = launcher();
    fs::write(state.join("presets/shell/tools/helper.data"), "shared").unwrap();
    f.run_expect_code(&["trust", "grant", "shell/tools/a", "--yes"], 0);
    for action in ["install", "upgrade"] {
        let blocked = f.run_no_color(&[action, "shell/tools/a", "--yes"]);
        assert_failed_with(&blocked, "shell/tools/b");
        assert_eq!(read(), mixed);
        assert!(!installed.join("helper.data").exists());
    }
    f.run_expect_code(&["trust", "grant", "shell/tools/b", "--yes"], 0);
    // Upgrade normalizes the suffix to its category (ADR 0022). Install
    // keeps the command selection and must leave the sibling unreceipted.
    f.run_expect_code(&["install", "shell/tools/a", "--yes"], 0);
    assert_eq!(read().entries.len(), 1);
    assert_eq!(launcher(), before);
    f.run_expect_code(&["uninstall", "shell/tools/a", "--yes"], 0);
    assert_eq!(launcher(), before);
    assert_eq!(fs::read(installed.join("helper.data")).unwrap(), b"shared");
    assert_eq!(
        fs::read(installed.join(if cfg!(windows) { "b.ps1" } else { "b.sh" })).unwrap(),
        b"# b\n"
    );
}

#[cfg(unix)]
mod stage38_parent_components {
    use super::*;
    use shine_core::runtime::ShellManifest;
    use std::os::unix::fs::{MetadataExt, symlink};

    fn run(f: &Fixture, args: &[&str], success: bool) {
        let result = f
            .command()
            .current_dir(f.0.join("project/sub"))
            .env("SHINE_CONFIG_DIR", "../../state")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{args:?}: {result:?}");
        if !success {
            assert_stderr_contains(&result, "shell/tools/b");
        }
    }

    fn mixed() -> Fixture {
        let f = shell_pair_fixture();
        fs::create_dir_all(f.0.join("project/sub")).unwrap();
        for name in ["a", "b"] {
            run(
                &f,
                &["trust", "grant", &format!("shell/tools/{name}"), "--yes"],
                true,
            );
        }
        run(&f, &["install", "shell/tools", "--yes"], true);
        let path = f.0.join("state/shell-manifest.toml");
        let mut manifest: ShellManifest =
            toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(manifest.entries.len(), 2);
        manifest.entries.retain(|entry| entry.command == "a");
        assert!(manifest.entries[0].snapshot_digest.is_some());
        fs::write(&path, toml::to_string(&manifest).unwrap()).unwrap();
        f
    }

    fn check_update(f: &Fixture, dependent: bool) {
        let state = f.0.join("state");
        let b = state.join("bin/b");
        let identity = || {
            (
                fs::read_link(&b).unwrap(),
                fs::symlink_metadata(&b).unwrap().ino(),
            )
        };
        let before = identity();
        let manifest = state.join("shell-manifest.toml");
        let original = fs::read(&manifest).unwrap();
        let tree = state.join("installed/shell/tools");
        fs::write(state.join("presets/shell/tools/helper.data"), "new").unwrap();
        run(f, &["trust", "grant", "shell/tools/a", "--yes"], true);
        let install = ["install", "shell/tools/a", "--yes"];
        if dependent {
            run(f, &install, false);
            assert_eq!(original, fs::read(&manifest).unwrap());
            assert!(!tree.join("helper.data").exists());
            run(f, &["trust", "grant", "shell/tools/b", "--yes"], true);
        }
        run(f, &install, true);
        assert_eq!(fs::read(tree.join("helper.data")).unwrap(), b"new");
        assert_eq!(identity(), before);
        let after: ShellManifest = toml::from_str(&fs::read_to_string(manifest).unwrap()).unwrap();
        assert_eq!(after.entries.len(), 1);
        assert_eq!(after.entries[0].command, "a");
        run(f, &["uninstall", "shell/tools/a", "--yes"], true);
        assert_eq!(identity(), before);
        assert_eq!(tree.exists(), dependent);
        assert_eq!(
            fs::read(b).unwrap(),
            if dependent {
                b"# b\n".as_slice()
            } else {
                b"outside".as_slice()
            }
        );
    }

    #[test]
    fn original_absolute_target() {
        let f = mixed();
        let link = fs::read_link(f.0.join("state/bin/b")).unwrap();
        assert!(
            link.is_absolute()
                && link
                    .components()
                    .any(|part| part == std::path::Component::ParentDir),
            "{link:?}"
        );
        check_update(&f, true);
    }

    #[test]
    fn relative_target() {
        let f = mixed();
        let b = f.0.join("state/bin/b");
        fs::remove_file(&b).unwrap();
        symlink("../installed/shell/tools/b.sh", b).unwrap();
        check_update(&f, true);
    }

    fn alias_fixture() -> Fixture {
        let f = mixed();
        let bin = f.0.join("state/bin");
        fs::remove_file(bin.join("b")).unwrap();
        symlink(f.0.join("state/installed/shell"), bin.join("via")).unwrap();
        symlink("via/../shell/tools/b.sh", bin.join("b")).unwrap();
        f
    }

    #[test]
    fn alias_before_parent() {
        check_update(&alias_fixture(), true);
    }

    #[test]
    fn category_removal_cannot_claim_a_link_through_an_alias() {
        let f = alias_fixture();
        let bin = f.0.join("state/bin");
        run(&f, &["uninstall", "shell/tools", "--yes"], true);
        assert_eq!(fs::read(bin.join("b")).unwrap(), b"# b\n");
        assert_eq!(
            fs::read_link(bin.join("b")).unwrap(),
            PathBuf::from("via/../shell/tools/b.sh")
        );
    }

    #[test]
    fn outside_alias_does_not_claim_snapshot() {
        let f = mixed();
        let bin = f.0.join("state/bin");
        let outside = f.0.join("other");
        fs::create_dir_all(outside.join("sub/child")).unwrap();
        fs::create_dir_all(outside.join("installed/shell/tools")).unwrap();
        fs::write(outside.join("installed/shell/tools/b.sh"), "outside").unwrap();
        fs::remove_file(bin.join("b")).unwrap();
        symlink(outside.join("sub/child"), bin.join("via")).unwrap();
        symlink("via/../../installed/shell/tools/b.sh", bin.join("b")).unwrap();
        check_update(&f, false);
    }

    #[test]
    fn uninstall_keeps_script_without_any_upgrade() {
        let f = mixed();
        run(&f, &["uninstall", "shell/tools/a", "--yes"], true);
        assert_eq!(fs::read(f.0.join("state/bin/b")).unwrap(), b"# b\n");
    }
}

#[cfg(unix)]
#[path = "support/runtime_swap.rs"]
mod runtime_swap;

mod stage42 {
    use super::*;
    use std::time::{Duration, Instant};

    struct Projects {
        f: Fixture,
        state: PathBuf,
        sources: PathBuf,
        app: PathBuf,
        rendered: PathBuf,
        sys: PathBuf,
    }

    impl Projects {
        fn new(mode: &str) -> Self {
            let f = sys_output_fixture();
            let state = f.0.join("state");
            let sources = state.join("presets");
            let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
            let shell = sources.join("shell/tools");
            fs::create_dir_all(&shell).unwrap();
            fs::write(shell.join("shine.toml"),format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\ntransforms=['template']\n[files.permissions]\nschema_version=1\nenvironment=[{{name='TEAM',sensitivity='plain'}}]\n")).unwrap();
            fs::write(shell.join(script), "# shell @@TEAM@@\n").unwrap();
            let meta = write_app_fixture(&f, "demo", "demo", &["data"]);
            fs::write(meta,"metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nenvironment=[{name='TEAM',sensitivity='plain'}]\n[[files]]\nsource='data'\ntransforms=['template']\n").unwrap();
            fs::write(sources.join("app/demo/data"), "app @@TEAM@@").unwrap();
            for os in ["macos", "ubuntu", "arch", "windows"] {
                let dir = sources.join("sys").join(os);
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join("shine.toml"),"version=2\n[[items]]\nid='plain'\nlabel='Plain'\nmode='managed'\ndriver='managed-file'\npermissions={schema_version=1,environment=[{name='TEAM',sensitivity='plain'}]}\n[items.config]\nsource='managed.txt'\ntarget='~/.config/plain.txt'\ntransforms=['template']\n").unwrap();
                fs::write(dir.join("managed.txt"), "sys @@TEAM@@").unwrap();
            }
            fs::write(
                state.join("config.toml"),
                format!("schema_version=3\nexternal_shell_mode='{mode}'\n"),
            )
            .unwrap();
            for project in ["alpha", "beta"] {
                let dir = f.0.join(project);
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join("shine.config.toml"),format!("presets_dir='missing'\napp_default_dest_root='private'\n[env]\nTEAM='PROJECT_{project}'\n")).unwrap();
                fs::write(
                    dir.join("shine.env.toml"),
                    format!("TEAM='SIDECAR_{project}'\n"),
                )
                .unwrap();
            }
            let this = Self {
                app: f.0.join("home/demo/data"),
                rendered: state.join("rendered/shell/tools").join(script),
                sys: f.0.join("home/.config/plain.txt"),
                f,
                state,
                sources,
            };
            this.user("one");
            this
        }

        fn user(&self, value: &str) {
            fs::write(
                self.state.join("shine.env.toml"),
                format!("TEAM='{value}'\n"),
            )
            .unwrap();
        }

        fn command(&self, project: &str, args: &[&str]) -> Command {
            let mut c = self.f.command();
            c.env("SHINE_PRESETS", &self.sources)
                .env("NO_COLOR", "1")
                .current_dir(self.f.0.join(project))
                .args(args);
            c
        }

        #[track_caller]
        fn run(&self, project: &str, args: &[&str]) -> String {
            let out = self.command(project, args).output().unwrap();
            assert!(out.status.success(), "{project} {args:?}: {out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(
                !text.contains("PROJECT_") && !text.contains("SIDECAR_"),
                "{text}"
            );
            text
        }

        fn install(&self, development: bool) {
            let mut grant = vec!["trust", "grant", "shell/tools/tool", "--yes"];
            if development {
                grant.push("--development");
            }
            self.run("alpha", &grant);
            self.run("alpha", &["install", "shell/tools/tool", "--yes"]);
            self.run("beta", &["install", "app/demo", "--yes"]);
            seed_legacy(&self.f, "plain", ".config/plain.txt");
            fs::File::create(self.state.join("sys-lifecycle.lock")).unwrap();
            self.assert_outputs("one");
        }

        fn assert_outputs(&self, value: &str) {
            assert_eq!(
                fs::read_to_string(&self.app).unwrap(),
                format!("app {value}")
            );
            assert_eq!(
                fs::read_to_string(&self.rendered).unwrap(),
                format!("# shell {value}\n")
            );
            assert_eq!(fs::read_to_string(&self.sys).unwrap(), "same bytes");
        }

        fn blocked_upgrade(&self, domain: &str, change: impl FnOnce()) -> Output {
            self.waiting_upgrade(
                domain,
                if domain == "admin" { "shell" } else { "app" },
                &["upgrade", "--yes"],
                change,
            )
        }

        fn waiting_upgrade(
            &self,
            domain: &str,
            held: &str,
            args: &[&str],
            change: impl FnOnce(),
        ) -> Output {
            let blocked = if domain == "admin" {
                self.f.0.join("tmp/shine-admin.lockfile")
            } else {
                self.state.join(format!("{domain}-lifecycle.lock"))
            };
            let lock = fs::File::options()
                .read(true)
                .write(true)
                .open(blocked)
                .unwrap();
            lock.try_lock().unwrap();
            let probe = fs::File::options()
                .read(true)
                .write(true)
                .open(self.state.join(format!("{held}-lifecycle.lock")))
                .unwrap();
            let mut child = self
                .command("beta", args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(25);
            loop {
                match probe.try_lock() {
                    Err(fs::TryLockError::WouldBlock) => break,
                    Ok(()) => probe.unlock().unwrap(),
                    Err(err) => panic!("{err}"),
                }
                assert!(
                    child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                    "missing {domain} wait"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            if domain == "admin" {
                // Allow the initial observation under the lifecycle lock to finish.
                std::thread::sleep(Duration::from_millis(350));
                assert!(child.try_wait().unwrap().is_none());
                assert!(matches!(
                    probe.try_lock(),
                    Err(fs::TryLockError::WouldBlock)
                ));
            }
            change();
            drop(lock);
            child.wait_with_output().unwrap()
        }
    }

    #[cfg(unix)]
    fn swapped_runtime(domain: &str, args: &[&str], alias: bool, equivalent: bool) {
        use runtime_swap::{duplicate, files};
        use std::os::unix::fs::symlink;

        let mut p = Projects::new("snapshot");
        let independent = p.f.0.join("external");
        fs::rename(&p.sources, &independent).unwrap();
        p.sources = independent;
        let a = p.f.0.join("a");
        let b = p.f.0.join("b");
        if alias {
            fs::rename(&p.state, &a).unwrap();
            symlink(&a, &p.state).unwrap();
        }
        if domain == "sys" {
            seed_legacy(&p.f, "plain", ".config/plain.txt");
        }
        if domain == "shell" {
            p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
        }
        if args[0] == "upgrade" {
            p.run("alpha", &["install", "app/demo", "--yes"]);
            fs::write(p.sources.join("app/demo/data"), "new @@TEAM@@").unwrap();
        }
        fs::File::create(p.f.0.join("tmp/shine-admin.lockfile")).unwrap();
        fs::File::create(p.state.join(format!("{domain}-lifecycle.lock"))).unwrap();
        let held = duplicate(&p.state, &b, domain);
        let before = files(&p.state);
        let home = p.f.0.join("home");
        let targets = files(&home);
        let out = p.waiting_upgrade("admin", domain, args, || {
            if alias {
                fs::remove_file(&p.state).unwrap();
                symlink(if equivalent { &a } else { &b }, &p.state).unwrap();
            } else {
                fs::rename(&p.state, &a).unwrap();
                fs::rename(&b, &p.state).unwrap();
            }
        });
        assert_eq!(out.status.success(), equivalent, "{args:?}: {out:?}");
        if equivalent {
            assert_eq!(fs::read(&p.app).unwrap(), b"app one");
            assert!(a.join("app-manifest.toml").is_file());
            assert_eq!(files(&b), before);
        } else {
            assert_stderr_contains(&out, "retry");
            assert_eq!(files(&home), targets);
            assert_eq!(files(&a), before);
            assert_eq!(files(&p.state), before);
            drop(held);
            // The duplicate intentionally omits the release cache. Keep the retry local.
            p.f.cache_stable_version("state");
            p.run("beta", args);
            let manifest = PathBuf::from(format!("{domain}-manifest.toml"));
            let saved = fs::read(p.state.join(&manifest)).unwrap();
            assert_ne!(before.get(&manifest), Some(&saved));
            match domain {
                "app" if args[0] == "upgrade" => assert_eq!(fs::read(&p.app).unwrap(), b"new one"),
                "app" => assert_eq!(fs::read(&p.app).unwrap(), b"app one"),
                "shell" => assert_eq!(fs::read(&p.rendered).unwrap(), b"# shell one\n"),
                "sys" => assert!(!p.sys.try_exists().unwrap()),
                _ => panic!("missing retry check for {args:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn stage46_redirected_runtime_stops_before_any_domain_write() {
        for (domain, args) in [
            ("app", &["install", "app/demo", "--yes"][..]),
            ("app", &["upgrade", "app/demo", "--yes"]),
            ("app", &["upgrade", "--yes"]),
            ("shell", &["install", "shell/tools/tool", "--yes"]),
            ("sys", &["sys", "disable", "plain", "--yes"]),
        ] {
            swapped_runtime(domain, args, true, false);
        }
    }

    #[cfg(unix)]
    #[test]
    fn stage46_replacing_runtime_at_the_same_path_stops_install() {
        swapped_runtime("app", &["install", "app/demo", "--yes"], false, false);
    }

    #[cfg(unix)]
    #[test]
    fn stage46_relinking_to_the_same_runtime_allows_install() {
        swapped_runtime("app", &["install", "app/demo", "--yes"], true, true);
    }

    #[cfg(unix)]
    #[test]
    fn stage46_shell_checks_both_held_locks_after_admin_wait() {
        for domain in ["app", "shell"] {
            let p = Projects::new("snapshot");
            let args = ["install", "shell/tools/tool", "--yes"];
            p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
            fs::File::create(p.f.0.join("tmp/shine-admin.lockfile")).unwrap();
            fs::File::create(p.state.join("shell-lifecycle.lock")).unwrap();
            let lock = p.state.join(format!("{domain}-lifecycle.lock"));
            let other = p.f.0.join("replacement");
            let held = fs::File::create(&other).unwrap();
            held.try_lock().unwrap();
            let before = runtime_swap::files(&p.state);
            let out = p.waiting_upgrade("admin", "shell", &args, || {
                fs::rename(&other, &lock).unwrap();
            });
            assert!(!out.status.success(), "{domain}: {out:?}");
            assert_stderr_contains(&out, "retry");
            assert_eq!(runtime_swap::files(&p.state), before);
            drop(held);
            p.run("beta", &args);
            assert!(p.rendered.exists());
        }
    }

    #[test]
    fn batch_rechecks_later_domains_after_first_lock_wait() {
        let p = Projects::new("snapshot");
        p.install(false);
        p.user("two");
        let before = fs::read(p.state.join("shell-manifest.toml")).unwrap();
        let out = p.blocked_upgrade("shell", || fs::write(&p.app, "user edit").unwrap());
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(
            fs::read_to_string(&p.rendered).unwrap(),
            "# shell one\n",
            "{out:?}"
        );
        assert_eq!(
            fs::read(p.state.join("shell-manifest.toml")).unwrap(),
            before
        );
        assert_stderr_contains(&out, "revalidate the App upgrade");
        assert_eq!(fs::read(&p.app).unwrap(), b"user edit");
        assert_eq!(fs::read(&p.sys).unwrap(), b"same bytes");
    }

    #[test]
    fn batch_waiting_on_admin_lock_observes_the_other_domains_but_ignores_projects() {
        let p = Projects::new("snapshot");
        p.install(false);
        p.user("two");
        let before = upgrade_tree_state(&p.state);
        let out = p.blocked_upgrade("admin", || fs::write(&p.app, "personal").unwrap());
        assert!(!out.status.success(), "{out:?}");

        assert_eq!(fs::read(&p.app).unwrap(), b"personal");
        assert_eq!(before, upgrade_tree_state(&p.state));
        fs::write(&p.app, "app one").unwrap();
        let out = p.blocked_upgrade("admin", || {
            fs::write(p.f.0.join("beta/shine.config.toml"), "bad=[").unwrap()
        });
        assert!(out.status.success(), "{out:?}");
        p.assert_outputs("two");
    }

    #[test]
    fn projects_share_outputs_approvals_and_read_only_convergence() {
        for mode in ["snapshot", "live"] {
            let p = Projects::new(mode);
            p.f.cache_stable_version("state");
            p.install(mode == "live");
            let home = p.f.0.join("home");
            let snapshot = || [upgrade_tree_state(&home), upgrade_tree_state(&p.state)];
            let before = snapshot();
            let args = ["upgrade", "--verbose", "--full-plan"];
            let first = p.run("alpha", &args);
            assert_eq!(first.matches("Fingerprint").count(), 3, "{first}");
            assert!(first.contains("environment plain TEAM"), "{first}");
            assert_eq!(first, p.run("beta", &args));
            assert_eq!(
                p.run("alpha", &["app", "info", "demo"]),
                p.run("beta", &["app", "info", "demo"])
            );
            for target in ["app/demo/data", "shell/tools/tool"] {
                p.run("beta", &["update", target]);
                p.run("beta", &["upgrade", target, "--yes"]);
            }
            let sys = p.run("beta", &["sys", "list"]);
            assert!(
                sys.contains("Legacy managed-file")
                    && sys.contains("shine sys disable --dry-run -- plain"),
                "{sys}"
            );
            assert_eq!(before, snapshot(), "{mode}");
            fs::write(p.f.0.join("beta/shine.env.toml"), "invalid=[").unwrap();
            assert_eq!(first, p.run("beta", &args));
            assert_eq!(before, snapshot());
            p.user("two");
            p.run("alpha", &["upgrade", "app/demo", "--yes"]);
            assert_eq!(fs::read(&p.app).unwrap(), b"app two");
            assert_eq!(fs::read(&p.sys).unwrap(), b"same bytes");

            p.run("beta", &["upgrade", "shell/tools/tool", "--yes"]);
            p.assert_outputs("two");
            p.user("three");
            p.run("beta", &["upgrade", "--yes"]);
            p.assert_outputs("three");
            let after = snapshot();
            assert_ne!(first, p.run("alpha", &args));
            assert_eq!(after, snapshot());
            // An Env permission still requires ordinary review even at equal
            // bytes. Exercise actual convergence with a static source as well.
            write_app_fixture(&p.f, "demo", "demo", &["data"]);
            p.run("alpha", &["upgrade", "app/demo", "--yes"]);
            assert_eq!(fs::read(&p.app).unwrap(), b"managed");
            for domain in ["app", "shell"] {
                fs::remove_file(p.state.join(format!("{domain}-lifecycle.lock"))).unwrap();
            }
            let converged = snapshot();
            for project in ["alpha", "beta"] {
                assert!(p.run(project, &args).contains("Nothing to upgrade."));
                assert_eq!(converged, snapshot());
            }
            for target in ["app/demo", "shell/tools"] {
                p.run("beta", &["uninstall", target, "--yes"]);
            }
            p.run("beta", &["sys", "disable", "plain", "--yes"]);
            for path in [&p.app, &p.rendered, &p.sys] {
                assert!(!path.exists(), "{path:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn manual_generator_runs_only_on_install_and_explicit_refresh() {
        use std::os::unix::fs::PermissionsExt;
        let p = Projects::new("snapshot");
        p.f.cache_stable_version("state");
        let app = p.sources.join("app/demo");
        let script = app.join("generate.sh");
        fs::write(app.join("shine.toml"),"metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nfilesystem=[{access=['execute'],base='preset',path='generate.sh'}]\nenvironment=[{name='TEAM',sensitivity='plain'}]\n[[files]]\nsource='data'\ngenerator={script='generate.sh',env=[{source='TEAM',sensitivity='plain'}],when_env='TEAM',auto=false}\n").unwrap();
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$TEAM\" >> \"$HOME/calls\"\nprintf '%s' \"$TEAM\"\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        p.run("alpha", &["trust", "grant", "app/demo", "--yes"]);
        p.run("alpha", &["install", "app/demo", "--yes"]);
        let calls = p.f.0.join("home/calls");
        assert_eq!(fs::read(&calls).unwrap(), b"one\n");
        p.user("two");
        let before = upgrade_tree_state(&p.state);
        for args in [
            &["app", "info", "demo"][..],
            &["update", "app/demo"],
            &["upgrade", "app/demo", "--yes"],
            &["upgrade", "--yes"],
        ] {
            p.run("beta", args);
            assert_eq!(fs::read(&calls).unwrap(), b"one\n");
            assert_eq!(fs::read(&p.app).unwrap(), b"one");
        }
        assert_eq!(before, upgrade_tree_state(&p.state));
        p.run("beta", &["app", "refresh", "demo", "data", "--yes"]);
        assert_eq!(fs::read(&calls).unwrap(), b"one\ntwo\n");
        assert_eq!(fs::read(&p.app).unwrap(), b"two");
    }

    #[test]
    fn shell_command_suffix_updates_the_installed_category_across_projects() {
        let p = Projects::new("snapshot");
        let dir = p.sources.join("shell/tools");
        let script = if cfg!(windows) {
            "second.ps1"
        } else {
            "second.sh"
        };
        let meta = dir.join("shine.toml");
        let text = fs::read_to_string(&meta).unwrap();
        fs::write(
            &meta,
            format!("{text}\n[[files]]\nsource='{script}'\ntarget='second'\n"),
        )
        .unwrap();
        fs::write(dir.join(script), "# before\n").unwrap();
        for command in ["tool", "second"] {
            p.run(
                "alpha",
                &["trust", "grant", &format!("shell/tools/{command}"), "--yes"],
            );
        }
        p.run("alpha", &["install", "shell/tools", "--yes"]);
        let other = p.state.join("installed/shell/tools").join(script);
        assert_eq!(fs::read(&other).unwrap(), b"# before\n");
        fs::write(dir.join(script), "# after\n").unwrap();
        let args = ["upgrade", "shell/tools/tool", "--yes"];
        p.run("beta", &["trust", "grant", "shell/tools/tool", "--yes"]);
        let denied = p.command("beta", &args).output().unwrap();
        assert!(!denied.status.success(), "{denied:?}");
        assert_eq!(fs::read(&other).unwrap(), b"# before\n");
        p.run("beta", &["trust", "grant", "shell/tools/second", "--yes"]);
        p.run("beta", &args);
        assert_eq!(fs::read(&other).unwrap(), b"# after\n");
        assert!(
            p.run("alpha", &["upgrade", "shell/tools"])
                .contains("Nothing to upgrade.")
        );
    }

    #[test]
    fn first_wait_rechecks_both_app_files() {
        let p = Projects::new("snapshot");
        write_app_fixture(&p.f, "demo", "demo", &["data", "second"]);
        p.run("alpha", &["install", "app/demo", "--yes"]);
        let other = p.app.with_file_name("second");
        for file in ["data", "second"] {
            fs::write(p.sources.join("app/demo").join(file), "new").unwrap();
        }
        p.assert_pair("app", &p.app, &other, b"managed", b"new");
    }

    #[test]
    fn first_wait_rechecks_both_shell_outputs() {
        let p = Projects::new("snapshot");
        let dir = p.sources.join("shell/tools");
        let name = if cfg!(windows) { "z.ps1" } else { "z.sh" };
        let path = dir.join("shine.toml");
        let first = fs::read_to_string(&path).unwrap();
        let second = first
            .trim_start_matches("metadata_schema_version=2\n")
            .replace("tool", "z");
        fs::write(path, format!("{first}{second}")).unwrap();
        fs::write(dir.join(name), "# shell @@TEAM@@\n").unwrap();
        for command in ["tool", "z"] {
            p.run(
                "alpha",
                &["trust", "grant", &format!("shell/tools/{command}"), "--yes"],
            );
        }
        p.run("alpha", &["install", "shell/tools", "--yes"]);
        p.user("two");
        p.assert_pair(
            "shell",
            &p.rendered,
            &p.rendered.with_file_name(name),
            b"# shell one\n",
            b"# shell two\n",
        );
    }

    impl Projects {
        fn assert_pair(
            &self,
            domain: &str,
            first: &std::path::Path,
            second: &std::path::Path,
            before: &[u8],
            after: &[u8],
        ) {
            let manifest = self.state.join(format!("{domain}-manifest.toml"));
            let receipt = fs::read(&manifest).unwrap();
            let args = ["upgrade", "--yes"];
            let out = self.waiting_upgrade("admin", domain, &args, || {
                assert_eq!(fs::read(first).unwrap(), before);
                assert_eq!(fs::read(second).unwrap(), before);
                fs::write(second, "local edit").unwrap();
            });
            assert_eq!(fs::read(first).unwrap(), before, "{out:?}");
            assert_eq!(fs::read(second).unwrap(), b"local edit", "{out:?}");
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(fs::read(&manifest).unwrap(), receipt);
            assert!(
                !self
                    .state
                    .join(format!("{domain}-operation-journal.toml"))
                    .exists()
            );
            fs::write(second, before).unwrap();
            let ok = self.waiting_upgrade("admin", domain, &args, || {
                fs::write(self.f.0.join("beta/shine.env.toml"), "broken=[").unwrap()
            });
            assert!(ok.status.success(), "{ok:?}");
            assert_eq!(fs::read(first).unwrap(), after);
            assert_eq!(fs::read(second).unwrap(), after);
        }
    }

    #[test]
    fn first_wait_targeted_shell_keeps_a_concurrent_render_edit() {
        let p = Projects::new("snapshot");
        p.install(false);
        p.user("two");
        let args = ["upgrade", "shell/tools", "--yes"];
        let receipt = fs::read(p.state.join("shell-manifest.toml")).unwrap();
        for missing in [false, true] {
            if missing {
                fs::remove_file(&p.rendered).unwrap();
            }
            let out = p.waiting_upgrade("admin", "shell", &args, || {
                fs::write(&p.rendered, "local edit").unwrap()
            });
            assert_eq!(fs::read(&p.rendered).unwrap(), b"local edit", "{out:?}");
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(
                fs::read(p.state.join("shell-manifest.toml")).unwrap(),
                receipt
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p.rendered, fs::Permissions::from_mode(0o644)).unwrap();
            let out = p.waiting_upgrade("admin", "shell", &args, || {
                fs::set_permissions(&p.rendered, fs::Permissions::from_mode(0o600)).unwrap()
            });
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(
                fs::metadata(&p.rendered).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn stage43_legacy_link_waits_for_snapshot_and_fresh_approval() {
        let p = Projects::new("snapshot");
        let dir = p.sources.join("shell/tools");
        fs::write(
            dir.join("shine.toml"),
            "metadata_schema_version=2\n[[files]]\nsource='tool.sh'\ntarget='tool'\n",
        )
        .unwrap();
        fs::write(dir.join("tool.sh"), "# never invoked\n").unwrap();
        p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
        let link = p.state.join("bin/tool");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(dir.join("tool.sh"), &link).unwrap();
        for file in [
            p.f.0.join("tmp/shine-admin.lockfile"),
            p.state.join("shell-lifecycle.lock"),
        ] {
            fs::File::options()
                .append(true)
                .create(true)
                .open(file)
                .unwrap();
        }
        let expected = p.state.join("installed/shell/tools/tool.sh");
        let original = dir.join("tool.sh");
        for input in [p.state.join("shine.env.toml"), original.clone()] {
            let before = fs::read(&input).unwrap();
            let result = p.blocked_upgrade("admin", || {
                fs::write(&input, "# changed during wait\n").unwrap();
            });
            assert!(!result.status.success(), "{result:?}");
            assert_eq!(fs::read_link(&link).unwrap(), original);
            assert!(!expected.exists());
            assert!(!p.state.join("shell-manifest.toml").exists());
            assert!(!p.state.join("shell-operation-journal.toml").exists());
            assert!(!p.state.join("bin/tool.shine.rollback").exists());
            assert_eq!(fs::read(&link).unwrap(), fs::read(&original).unwrap());
            fs::write(input, before).unwrap();
        }
        let mut during = None;
        let result = p.blocked_upgrade("admin", || {
            during = Some(fs::read_link(&link).unwrap());
            fs::write(p.f.0.join("beta/shine.config.toml"), "[").unwrap();
        });
        assert_eq!(during.unwrap(), original);
        assert_eq!(fs::read_link(&link).unwrap(), expected);
        assert_eq!(fs::read(&original).unwrap(), b"# never invoked\n");
        assert!(result.status.success(), "{result:?}");
        assert_eq!(fs::read(&link).unwrap(), b"# never invoked\n");
        assert!(p.state.join("shell-manifest.toml").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn stage43_ordinary_install_blocks_legacy_switch_before_shared_writes() {
        for selection in ["shell/tools", "shell/tools/a"] {
            let p = Projects::new("snapshot");
            let dir = p.sources.join("shell/tools");
            fs::write(dir.join("shine.toml"),"metadata_schema_version=2\n[[files]]\nsource='a.sh'\ntarget='a'\n[[files]]\nsource='b.sh'\ntarget='b'\n").unwrap();
            for tool in ["a", "b"] {
                fs::write(dir.join(format!("{tool}.sh")), format!("# inert {tool}\n")).unwrap();
            }
            for tool in ["a", "b"] {
                p.run(
                    "alpha",
                    &["trust", "grant", &format!("shell/tools/{tool}"), "--yes"],
                );
            }
            let original = dir.join("a.sh");
            let link = p.state.join("bin/a");
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&original, &link).unwrap();
            let out = p
                .command("alpha", &["install", selection, "--yes"])
                .output()
                .unwrap();
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(fs::read_link(&link).unwrap(), original);
            for missing in [
                "shell-operation-journal.toml",
                "shell-manifest.toml",
                "bin/b",
                "bin/a.shine.rollback",
                "installed/shell/tools",
                "shell/profile.sh",
            ] {
                assert!(
                    p.state.join(missing).symlink_metadata().is_err(),
                    "{missing}: {out:?}"
                );
            }
            assert_stderr_contains(&out, "--replace-managed");
            p.run(
                "beta",
                &["install", "shell/tools", "--replace-managed", "--yes"],
            );
            let manifest = fs::read_to_string(p.state.join("shell-manifest.toml")).unwrap();
            for tool in ["a", "b"] {
                assert_eq!(
                    fs::read_link(p.state.join("bin").join(tool)).unwrap(),
                    p.state.join(format!("installed/shell/tools/{tool}.sh"))
                );
                assert!(manifest.contains(&format!("command = \"{tool}\"")));
            }
            assert!(!p.state.join("shell-operation-journal.toml").exists());
            p.run("alpha", &["upgrade", "shell/tools", "--yes"]);
            p.run("alpha", &["uninstall", "shell/tools", "--yes"]);
            assert!(original.is_file());
        }
    }

    #[cfg(unix)]
    fn legacy_switch(mode: &str) -> Projects {
        let p = Projects::new(mode);
        let dir = p.sources.join("shell/tools");
        let mut meta =
            String::from("metadata_schema_version=2\n[[files]]\nsource='a.sh'\ntarget='a'\n");
        if mode == "live" {
            meta.push_str("transforms=['template']\n");
        }
        meta.push_str("[[files]]\nsource='b.sh'\ntarget='b'\n");
        fs::write(dir.join("shine.toml"), meta).unwrap();
        fs::write(dir.join("a.sh"), "# original\n").unwrap();
        fs::write(dir.join("b.sh"), "# b\n").unwrap();
        for name in ["a", "b"] {
            let target = format!("shell/tools/{name}");
            let mut args = vec!["trust", "grant", &target, "--yes"];
            if mode == "live" {
                args.push("--development");
            }
            p.run("alpha", &args);
        }
        let link = p.state.join("bin/a");
        if mode == "snapshot" {
            p.run("alpha", &["install", "shell/tools/a", "--yes"]);
            fs::remove_file(&link).unwrap();
        }
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(dir.join("a.sh"), &link).unwrap();
        for file in [
            p.f.0.join("tmp/shine-admin.lockfile"),
            p.state.join("shell-lifecycle.lock"),
        ] {
            fs::File::options()
                .append(true)
                .create(true)
                .open(file)
                .unwrap();
        }
        p
    }

    #[cfg(unix)]
    #[test]
    fn stage43_install_blocks_live_switch_and_snapshot_receipt_drift() {
        for mode in ["snapshot", "live"] {
            let p = legacy_switch(mode);
            let manifest = p.state.join("shell-manifest.toml");
            let before = fs::read(&manifest).ok();
            let out = p
                .command("alpha", &["install", "shell/tools", "--yes"])
                .output()
                .unwrap();
            assert!(!out.status.success(), "{out:?}");
            assert!(
                p.state.join("bin/b").symlink_metadata().is_err(),
                "{mode}: {out:?}"
            );
            assert_eq!(fs::read(&manifest).ok(), before);
            assert!(!p.state.join("shell-operation-journal.toml").exists());
            assert!(!p.state.join("rendered/shell/tools/a.sh").exists());
            assert!(String::from_utf8_lossy(&out.stderr).contains("--replace-managed"));
            p.run(
                "beta",
                &["install", "shell/tools", "--replace-managed", "--yes"],
            );
            assert!(p.state.join("bin/b").exists());
            assert!(!p.state.join("shell-operation-journal.toml").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn stage43_live_switch_and_snapshot_repair_wait_for_approval() {
        for mode in ["snapshot", "live"] {
            let p = legacy_switch(mode);
            let original = p.sources.join("shell/tools/a.sh");
            let link = p.state.join("bin/a");
            let manifest = p.state.join("shell-manifest.toml");
            let before = fs::read(&manifest).ok();
            let mut during = None;
            let out = p.blocked_upgrade("admin", || {
                during = fs::read_link(&link).ok();
                p.user("edited");
            });
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(during.as_ref(), Some(&original), "{mode}: {out:?}");
            assert_eq!(fs::read_link(&link).unwrap(), original);
            assert_eq!(fs::read(&link).unwrap(), b"# original\n");
            assert_eq!(fs::read(&manifest).ok(), before);
            assert!(!p.state.join("rendered/shell/tools/a.sh").exists());
            assert!(!p.state.join("shell-operation-journal.toml").exists());
            p.run("alpha", &["upgrade", "shell/tools", "--yes"]);
            if mode == "live" {
                assert!(
                    fs::read_to_string(&link)
                        .unwrap()
                        .contains("__shell-render")
                );
                p.run("alpha", &["__shell-render", "shell/tools/a"]);
            } else {
                assert_eq!(
                    fs::read_link(&link).unwrap(),
                    p.state.join("installed/shell/tools/a.sh")
                );
            }
        }
    }

    #[cfg(unix)]
    fn sibling_upgrade(changed: &str, repair: bool) -> Projects {
        let p = Projects::new("snapshot");
        let dir = p.sources.join("shell/tools");
        let metadata = |selected: &str| {
            let mut value = String::from("metadata_schema_version=2\n");
            for tool in ["a", "b"] {
                value.push_str(&format!("[[files]]\nsource='{tool}.sh'\ntarget='{tool}'\n"));
                if tool == selected {
                    value.push_str("transforms=['template']\n");
                }
            }
            fs::write(dir.join("shine.toml"), value).unwrap();
        };
        let grant = || {
            for tool in ["a", "b"] {
                p.run(
                    "alpha",
                    &["trust", "grant", &format!("shell/tools/{tool}"), "--yes"],
                );
            }
        };
        for file in ["a.sh", "b.sh", "helper"] {
            fs::write(dir.join(file), "# original\n").unwrap();
        }
        metadata("");
        grant();
        p.run("alpha", &["install", "shell/tools", "--yes"]);
        if repair {
            let link = p.state.join("bin").join(changed);
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(dir.join(format!("{changed}.sh")), &link).unwrap();
            fs::write(dir.join("helper"), "# changed\n").unwrap();
        } else {
            metadata(changed);
        }
        grant();
        p
    }

    #[cfg(unix)]
    #[test]
    fn stage43_shared_snapshot_passes_only_committed_sibling_receipts() {
        for (changed, target, repair) in [
            ("b", None, false),
            ("b", Some("shell/tools"), false),
            ("b", Some("shell/tools/b"), false),
            ("a", Some("shell/tools"), false),
            ("b", Some("shell/tools"), true),
        ] {
            let p = sibling_upgrade(changed, repair);
            let mut args = vec!["upgrade", "--yes"];
            args.extend(target);
            p.run("beta", &args);
            let tree = p.state.join("installed/shell/tools");
            let expected = if repair {
                assert_eq!(fs::read(tree.join("helper")).unwrap(), b"# changed\n");
                tree
            } else {
                p.state.join("rendered/shell/tools")
            };
            assert_eq!(
                fs::read_link(p.state.join("bin").join(changed)).unwrap(),
                expected.join(format!("{changed}.sh"))
            );
            let manifest = p.state.join("shell-manifest.toml");
            let before = fs::read(&manifest).unwrap();
            p.run("beta", &args);
            assert_eq!(fs::read(&manifest).unwrap(), before);
            assert!(!p.state.join("shell-operation-journal.toml").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn stage43_shared_snapshot_refuses_external_receipt_changes() {
        let p = sibling_upgrade("b", false);
        let path = p.state.join("shell-manifest.toml");
        let mut m: shine_core::runtime::ShellManifest =
            toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        m.entries
            .iter_mut()
            .find(|e| e.command == "b")
            .unwrap()
            .needs_source = true;
        let modified = toml::to_string(&m).unwrap();
        let out = p.blocked_upgrade("admin", || fs::write(&path, &modified).unwrap());
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), modified);
        assert!(!p.state.join("rendered/shell/tools/b.sh").exists());
        assert!(!p.state.join("shell-operation-journal.toml").exists());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_missing_config_preserves_personal_scripts_until_migration() {
    let (f, _) = sys_shell_selection_fixture().await;
    f.init_migration_files();
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    let dir = f.0.join("home/.shine/profile");
    let active = dir.join("macos-sys.post.sh");
    fs::copy(&active, dir.join("macos-sys.post.base.sh")).unwrap();
    fs::write(&active, "personal\n").unwrap();
    let config = f.0.join("state/config.toml");
    fs::remove_file(&config).unwrap();
    for args in [
        &["upgrade", "--yes"][..],
        &["sys", "refresh", "--yes"],
        &["sys", "detach", "--yes"],
    ] {
        f.run_expect_code(args, 1);
        assert!(!config.exists());
        assert_eq!(fs::read(&active).unwrap(), b"personal\n");
    }
    f.run_expect_code(&["env", "set", "COLOR", "blue", "--global"], 0);
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("schema_version = 2")
    );
    f.run_expect_code(&["upgrade", "--yes"], 1);
    assert_eq!(fs::read(&active).unwrap(), b"personal\n");
    fs::remove_file(&config).unwrap();
    let output = f.run_expect_code(&["state", "migrate", "--yes"], 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains(".bak."));
    assert!(
        fs::read_to_string(config)
            .unwrap()
            .contains("schema_version = 3")
    );
    assert!(
        fs::read_dir(dir).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .contains(".bak.")
            && fs::read(e.path()).unwrap() == b"personal\n")
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_type_change_protects_active_software_receipt() {
    let (f, _) = sys_shell_selection_fixture().await;
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    let file = f.0.join("state/presets/sys/macos/shine.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("zsh-only", "gone")
            .replace(
                "'managed'\nlabel = 'Managed retained'",
                "'zsh-only'\nlabel = 'Managed retained'",
            ),
    )
    .unwrap();
    let receipt = f.0.join("state/sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 1);
    assert_eq!(fs::read(&receipt).unwrap(), before);
    f.run_expect_code(&["sys", "disable", "zsh-only", "--yes"], 0);
    assert!(!f.0.join("home/.shine/profile/macos-sys.post.sh").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_detached_disable_and_inapplicable_bootstrap_only_change_intent() {
    let (f, os) = sys_shell_selection_fixture().await;
    let file = f.0.join("state/presets/sys").join(os).join("shine.toml");
    let metadata = fs::read_to_string(&file).unwrap();
    fs::write(&file, metadata.replace("['bash', 'powershell']", "['zsh']")).unwrap();
    for id in ["shared", "zsh-only"] {
        f.run_expect_code(&["sys", "enable", id, "--yes"], 0);
    }
    f.run_expect_code(&["sys", "detach", "--yes"], 0);
    let home = f.0.join("home");
    let lock = home.join(".shine/sys-profile.lock");
    fs::remove_file(&lock).unwrap();
    let before = upgrade_tree_state(&home);
    f.run_expect_code(&["sys", "disable", "shared", "--yes"], 0);
    fs::write(&file, &metadata).unwrap();
    f.run_expect_code(&["sys", "bootstrap", "shared", "--yes"], 0);
    let fragment = file.with_file_name("fragment.sh");
    fs::write(&fragment, "# intentionally empty\n").unwrap();
    fs::write(
        &file,
        metadata.replace("path = '$HOME/zsh-only/bin'", "fragment = 'fragment.sh'"),
    )
    .unwrap();
    for flag in ["--diff", "--yes"] {
        let out = f.run_expect_code(&["sys", "refresh", flag], 0);
        assert!(String::from_utf8_lossy(&out.stdout).contains("Nothing to refresh."));
    }
    fs::write(fragment, "echo requires-review\n").unwrap();
    f.run_expect_code(&["sys", "refresh", "--diff"], 1);
    assert_eq!(before, upgrade_tree_state(&home));
    let m = shine_core::runtime::SysRunManifest::parse(
        &fs::read(f.0.join("state/sys-manifest.toml")).unwrap(),
    )
    .unwrap();
    assert!(
        m.entries
            .iter()
            .any(|e| e.item_id == "zsh-only" && e.profile_enabled)
    );
    assert!(
        m.entries
            .iter()
            .any(|e| e.item_id == "shared" && !e.profile_enabled)
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_first_attachment_rejects_unsafe_login_but_detached_upgrade_is_independent() {
    let (f, _) = sys_shell_selection_fixture().await;
    let home = f.0.join("home");
    std::os::unix::fs::symlink(home.join(".present"), home.join(".zprofile")).unwrap();
    for op in ["enable", "bootstrap"] {
        f.run_expect_code(&["sys", op, "zsh-only", "--yes"], 1);
    }
    assert!(!home.join(".shine/profile/macos-sys.owner.json").exists());
    std::os::unix::fs::symlink(home.join(".present"), home.join(".zshrc")).unwrap();
    let app = write_app_fixture(&f, "notes", "notes", &["data"]);
    f.run_expect_code(&["install", "app/notes", "--yes"], 0);
    fs::write(app.with_file_name("data"), "new").unwrap();
    f.run_expect_code(&["upgrade", "--yes"], 0);
    assert_eq!(fs::read(home.join("notes/data")).unwrap(), b"new");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_queries_separate_software_detection_from_shared_startup_drift() {
    let (f, os) = sys_shell_selection_fixture().await;
    let info =
        |id: &str| String::from_utf8(f.run_expect_code(&["sys", "info", id], 0).stdout).unwrap();
    assert!(info("zsh-only").contains("shine sys enable zsh-only"));
    assert!(!info("plain").contains("Next:"));
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    let home = f.0.join("home");
    fs::remove_file(home.join(".present")).unwrap();
    assert!(info("zsh-only").contains("shine sys bootstrap zsh-only"));
    let meta = f.0.join("state/presets/sys").join(os).join("shine.toml");
    fs::write(
        &meta,
        fs::read_to_string(&meta)
            .unwrap()
            .replace("zsh-only/bin", "changed/bin"),
    )
    .unwrap();
    let before = upgrade_tree_state(&f.0);
    let list = f.run_expect_code(&["sys", "list"], 0);
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(
        text.contains("Shell integration: Update available"),
        "{text}"
    );
    let info = f.run_expect_code(&["sys", "info", "zsh-only", "--diff"], 0);
    assert_eq!(
        info.stdout,
        f.run_expect_code(&["info", "sys/zsh-only", "--diff"], 0)
            .stdout
    );
    let text = String::from_utf8_lossy(&info.stdout);
    assert!(
        text.contains("changed/bin")
            && text.contains("Installed      No")
            && text.contains("Enabled        Yes"),
        "{text}"
    );
    assert_eq!(before, upgrade_tree_state(&f.0));
    let post = home.join(".shine/profile/macos-sys.post.sh");
    fs::write(&post, "# shine sys/other\nexport PRIVATE_CANARY=1\n").unwrap();
    let info = f.run_expect_code(&["sys", "info", "zsh-only", "--diff"], 0);
    let text = String::from_utf8_lossy(&info.stdout);
    assert!(
        text.contains("shine update --diff") && !text.contains("CANARY"),
        "{text}"
    );
    f.run_expect_code(&["sys", "detach", "--yes"], 0);
    let list = f.run_expect_code(&["sys", "list"], 0);
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(
        text.contains("Not attached") && !text.contains("refresh"),
        "{text}"
    );
    assert!(!post.exists());
    fs::write(home.join(".present"), "").unwrap();
    let out = f.run_expect_code(&["sys", "info", "zsh-only"], 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("Not attached") && !text.contains("Next:"),
        "{text}"
    );
    fs::write(f.0.join("state/config.toml"), "schema_version=3\n").unwrap();
    let out = f.run_expect_code(&["sys", "info", "managed"], 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("Missing user configuration: DOMAIN, SERVERS")
            && !text.contains("sys enable"),
        "{text}"
    );
}

#[test]
fn sys_missing_legacy_file_clears_only_the_record() {
    let f = sys_managed_fixture("~/second", "");
    seed_legacy(&f, "one", "shared");
    fs::remove_file(f.0.join("home/shared")).unwrap();
    let receipt = f.0.join("state/sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    for (flag, expected) in [
        ("--dry-run", "would clear stale installation record"),
        ("--yes", "cleared stale installation record"),
    ] {
        let out = f.run_expect_code(&["sys", "disable", "one", flag], 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(expected) && !text.contains("would remove"),
            "{text}"
        );
        if flag == "--dry-run" {
            assert_eq!(fs::read(&receipt).unwrap(), before);
        }
    }
    assert!(!f.0.join("home/shared").exists());
    assert!(
        shine_core::runtime::SysRunManifest::parse(&fs::read(receipt).unwrap())
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn sys_disable_preview_and_execution_preserve_modified_files_with_or_without_backup() {
    let f = sys_managed_fixture("~/second", "");
    let home = f.0.join("home");
    fs::write(home.join("shared"), "original").unwrap();
    for (id, name) in [("one", "shared"), ("two", "second")] {
        seed_legacy(&f, id, name);
        let path = home.join(name);
        fs::write(&path, b"PRIVATE_EDIT\x00\xff").unwrap();
        let receipt = f.0.join("state/sys-manifest.toml");
        let saved = fs::read(&receipt).unwrap();
        for flag in ["--dry-run", "--yes"] {
            let before = upgrade_tree_state(&f.0);
            let out = f.run_expect_code(&["sys", "disable", id, flag], 1);
            let text = combined_output(&out);
            assert!(
                text.contains("was modified; keeping user content")
                    && !text.contains("would remove")
                    && !text.contains("PRIVATE_EDIT"),
                "{text}"
            );
            if flag == "--dry-run" {
                assert_eq!(before, upgrade_tree_state(&f.0));
            }
            assert_eq!(fs::read(&path).unwrap(), b"PRIVATE_EDIT\x00\xff");
            assert_eq!(fs::read(&receipt).unwrap(), saved);
            assert_eq!(
                fs::read(home.join("shared.shine.bak")).unwrap(),
                b"original"
            );
            assert!(!home.join("second.shine.bak").exists());
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sys_missing_file_with_backup_never_promises_restore_or_drops_evidence() {
    let f = sys_managed_fixture("~/second", "");
    let original = f.0.join("home/shared");
    fs::write(&original, "personal").unwrap();
    seed_legacy(&f, "one", "shared");
    let backup = f.0.join("home/shared.shine.bak");
    let receipt = f.0.join("state/sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    let managed = fs::read(&original).unwrap();
    fs::remove_file(&original).unwrap();
    for args in [
        &["sys", "list"][..],
        &["sys", "info", "one", "--diff"],
        &["info", "sys/one", "--diff"],
        &["update", "--diff"],
        &["sys", "refresh", "--diff"],
        &["sys", "refresh", "--yes"],
        &["upgrade", "--yes"],
    ] {
        let out = f.run_expect_code(args, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        if args.contains(&"sys") && !args.contains(&"refresh") {
            assert!(text.contains("backup is recorded"), "{out:?}");
        }
        assert!(
            !text.contains("shine sys enable one") && !text.contains("shine sys disable one"),
            "{text}"
        );
    }
    {
        let op = "disable";
        for flag in ["--dry-run", "--yes"] {
            let out = f.run_expect_code(&["sys", op, "one", flag], 1);
            let text = combined_output(&out);
            assert!(text.contains("backup is recorded"), "{text}");
            assert!(!original.exists());
            assert_eq!(fs::read(&backup).unwrap(), b"personal");
            assert_eq!(fs::read(&receipt).unwrap(), before);
        }
    }
    fs::write(&original, &managed).unwrap();
    let saved = backup.with_extension("saved");
    fs::rename(&backup, &saved).unwrap();
    for flag in ["--dry-run", "--yes"] {
        let out = f.run_expect_code(&["sys", "disable", "one", flag], 1);
        let text = combined_output(&out);
        assert!(
            text.contains("Cannot restore the recorded backup") && !text.contains("would remove"),
            "{text}"
        );
        assert_eq!(fs::read(&original).unwrap(), managed);
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert!(!backup.exists());
    }
    fs::rename(saved, &backup).unwrap();
    f.run_expect_code(&["sys", "disable", "one", "--dry-run"], 0);
    f.run_expect_code(&["sys", "disable", "one", "--yes"], 0);
    assert_eq!(fs::read(original).unwrap(), b"personal");
}

#[cfg(target_os = "macos")]
#[test]
fn sys_empty_refresh_avoids_account_lock_and_ignores_unrelated_links_and_owners() {
    let f = sys_managed_fixture("~/second", "");
    let home = f.0.join("home");
    let lock = home.join(".shine/sys-profile.lock");
    let rc = home.join(".zshrc");
    let personal = home.join("personal");
    fs::write(&personal, "echo mine\n").unwrap();
    std::os::unix::fs::symlink(&personal, &rc).unwrap();
    let profile = home.join(".shine/profile");
    for flag in ["--dry-run", "--diff", "--yes"] {
        let out = f.run_expect_code(&["sys", "refresh", flag], 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("Nothing to refresh.")
                && !text.contains("sys-init")
                && !text.contains("Shell integration:"),
            "{text}"
        );
        assert!(!lock.exists() && !profile.exists());
    }
    seed_legacy(&f, "one", "shared");
    let source = f.0.join("state/presets/sys/macos/data");
    fs::write(&source, "first").unwrap();
    f.run_expect_code(&["sys", "refresh", "--yes"], 0);
    assert_eq!(fs::read(home.join("shared")).unwrap(), b"same bytes");
    fs::create_dir_all(&profile).unwrap();
    let foreign = f.0.join("other");
    fs::create_dir_all(&foreign).unwrap();
    let owner = profile.join("macos-sys.owner.json");
    let recorded = serde_json::to_vec(&foreign).unwrap();
    fs::write(&owner, &recorded).unwrap();
    fs::write(&source, "second").unwrap();
    f.run_expect_code(&["sys", "refresh", "--skip-admin", "--yes"], 0);
    assert_eq!(fs::read(home.join("shared")).unwrap(), b"same bytes");
    assert_eq!(fs::read(owner).unwrap(), recorded);
    assert!(!lock.exists());
    assert_eq!(fs::read(personal).unwrap(), b"echo mine\n");
}

#[test]
fn sys_legacy_delivery_journals_recover_without_a_preset_or_runtime_upgrade() {
    use serde_json::json;
    use shine_core::install::hash_content;
    // The version-one file actions emitted by 2.14.2 and RC.1. Backup creation and
    // removal are exercised separately through the shared recovery and disable tests.
    for operation in ["create", "update", "relocate"] {
        for state in ["prepared", "applied", "receipt-committed"] {
            let mut f = Fixture::new();
            if cfg!(unix) {
                f.0 = f.0.canonicalize().unwrap();
            }
            let root = f.0.join("state");
            fs::create_dir_all(&root).unwrap();
            let home = f.0.join("home").canonicalize().unwrap();
            let one = home.join("one");
            let rollback = home.join("one.shine.rollback");
            let dest = if operation == "relocate" {
                home.join("two")
            } else {
                one.clone()
            };
            let old = hash_content(b"old");
            let new = hash_content(b"new");
            let (kind, undo) = match operation {
                "create" => (
                    json!({"kind":"create-managed-file","destination":dest,"desired_hash":new}),
                    "remove-created-if-unchanged",
                ),
                "update" => (
                    json!({"kind":"update-managed-file","destination":one,"rollback":rollback,"original_hash":old,"desired_hash":new}),
                    "restore-previous-if-unchanged",
                ),
                _ => (
                    json!({"kind":"relocate-managed-file","previous_destination":one,"previous_rollback":rollback,"desired_destination":dest,"previous_present":true,"previous_hash":old,"desired_hash":new}),
                    "restore-relocated-previous-if-unchanged",
                ),
            };
            let entry = |path: &PathBuf, hash| {
                json!({"os_id":"macos","item_id":"one","label":"One","managed":true,"updated_at":"1","status":"updated",
              "receipt":{"driver":"managed-file","version":1,"destination":path,"content_hash":hash,"privileged":false}})
            };
            let mut receipt = json!({"desired":entry(&dest,new)});
            if operation != "create" {
                receipt["previous"] = entry(&one, old);
                fs::write(if state == "prepared" { &one } else { &rollback }, b"old").unwrap();
            }
            if state != "prepared" {
                fs::write(&dest, b"new").unwrap();
            }
            let committed = state == "receipt-committed";
            if let Some(current) = receipt.get(if committed { "desired" } else { "previous" }) {
                fs::write(
                    root.join("sys-manifest.toml"),
                    toml::to_string(&json!({"schema_version":1,"entries":[current]})).unwrap(),
                )
                .unwrap();
            }
            let journal = root.join("sys-operation-journal.toml");
            let value = json!({"schema_version":1,"state":state,"action_ir":{"schema_version":1,"operation_id":"old","actions":[{"action_id":operation,"target":"sys/one","resource":dest,"kind":kind,"rollback":{"kind":undo}}]},
                "approval":{"schema_version":4,"plan_fingerprint":"0".repeat(64),"approved_permissions":[]},"receipt":receipt});
            fs::write(&journal, toml::to_string(&value).unwrap()).unwrap();
            let config = root.join("config.toml");
            if state != "prepared" {
                fs::write(&config, "schema_version=2\npresets_dir='missing'\n").unwrap();
            }
            if operation == "create" && state == "applied" {
                fs::write(root.join("missing"), b"retired source is not a directory").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let store = root.join("app-secret-manifest.json");
                    fs::write(&store, r#"{"version":2,"entries":[]}"#).unwrap();
                    fs::set_permissions(store, fs::Permissions::from_mode(0o600)).unwrap();
                }
            }
            fs::write(f.0.join("shine.config.toml"), "broken=[").unwrap();
            f.run_expect_code(&["sys", "recover", "--yes"], 0);
            assert!(!journal.exists() && !rollback.exists());
            assert_eq!(config.exists(), state != "prepared");
            if committed {
                assert_eq!(fs::read(&dest).unwrap(), b"new");
            } else if operation != "create" {
                assert_eq!(fs::read(&one).unwrap(), b"old");
            } else {
                assert!(!one.exists());
            }
            if operation == "relocate" {
                assert_eq!(one.exists(), !committed);
                assert_eq!(dest.exists(), committed);
            }
        }
    }
}

#[test]
fn sys_missing_config_and_unknown_recovery_evidence_cannot_be_initialized_as_current() {
    let f = Fixture::new();
    let root = f.0.join("state");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("sys-operation-journal.toml");
    fs::write(&path, "schema_version=999\n").unwrap();
    for args in [
        &["state", "migrate", "--dry-run"][..],
        &["state", "migrate"],
    ] {
        let output = f.run_expect_code(args, 1);
        assert_stderr_contains(&output, "shine sys recover");
        assert!(!root.join("config.toml").exists());
    }
    f.run_expect_code(&["env", "set", "--global", "KEY", "value"], 0);
    assert!(
        fs::read_to_string(root.join("config.toml"))
            .unwrap()
            .contains("schema_version = 2")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "schema_version=999\n");
}

fn stage_app_upgrade(f: &Fixture, name: &str) -> PathBuf {
    let meta = write_app_fixture(f, name, name, &["content"]);
    f.run_expect_code(&["install", &format!("app/{name}"), "--yes"], 0);
    fs::write(meta.with_file_name("content"), "updated").unwrap();
    f.0.join("home").join(name).join("content")
}

fn stage_protected_app_upgrade(f: &Fixture) -> PathBuf {
    f.cache_stable_version("state");
    let dest = stage_app_upgrade(f, "protected");
    let meta = f.0.join("state/presets/app/protected/shine.toml");
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(meta, format!("{base}{ADMIN_FILE}")).unwrap();
    dest
}

#[cfg(unix)]
#[test]
fn skip_admin_offers_personal_keys_only_from_selected_categories() {
    let f = Fixture::with_cached_version();
    let path = |name: &str| f.0.join("home").join(name).join("data");
    for name in ["demo", "protected"] {
        configure_json_category(&f, name, &["a"]);
        f.run_expect_code(&["install", &format!("app/{name}"), "--yes"], 0);
        configure_json_category(&f, name, &["a", "b"]);
        fs::write(path(name), br#"{"a":1,"b":9}"#).unwrap();
    }
    f.run_expect_code(&["upgrade", "--yes"], 0);
    let meta = f.0.join("state/presets/app/protected/shine.toml");
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(meta.with_file_name("other"), "admin").unwrap();
    fs::write(
        meta,
        format!("{base}[[files]]\nsource='other'\n{ADMIN_FILE}"),
    )
    .unwrap();
    let before = app_receipts(&f);
    let args = ["upgrade", "--skip-admin", "--review-keys"];
    let demo = f.0.join("state/presets/app/demo/shine.toml");
    let plain = fs::read_to_string(&demo).unwrap();
    for (adopt, admin) in [(false, false), (true, true), (true, false)] {
        // Only adopting the saved personal key would require a privileged write.
        if admin {
            fs::write(&demo, format!("{plain}{ADMIN_FILE}")).unwrap();
        }
        let mut chosen = false;
        let (status, text, approved) = run_json_review(&f, &args, !admin, |text| {
            if !chosen && text.contains("Cancel this upgrade") {
                assert!(
                    text.contains("How should Shine handle b in app/demo / data?"),
                    "{text}"
                );
                chosen = true;
                return Some(if adopt { b"j\r" } else { b"jj\r" });
            }
            None
        });
        assert!(chosen && text.contains("Skip app/protected"), "{text}");
        let applied = adopt && !admin;
        assert_eq!((status.success(), approved), (applied, applied), "{text}");
        if admin {
            assert!(!text.contains("Apply this upgrade?"), "{text}");
            for hint in ["Keep personal keys", "without --skip-admin"] {
                assert!(text.contains(hint), "{text}");
            }
            fs::write(&demo, &plain).unwrap();
        }
        let after = app_receipts(&f);
        assert_app_receipt_kept(&before, &after, "app/protected/data");
        assert!(!f.0.join("home/protected/other").exists());
        if !applied {
            assert_eq!(after, before);
        }
        let read = |name| {
            serde_json::from_slice::<serde_json::Value>(&fs::read(path(name)).unwrap()).unwrap()
        };
        assert_eq!(read("protected")["b"], 9);
        assert_eq!(read("demo")["b"], if applied { 2 } else { 9 });
    }
}

#[test]
fn skip_admin_reports_cache_maintenance_even_without_user_file_updates() {
    let f = Fixture::new();
    let protected = stage_protected_app_upgrade(&f);
    write_app_fixture(&f, "notes", "notes", &["data"]);
    f.run_expect_code(&["install", "app/notes", "--yes"], 0);
    // The same installed files are current, but the default runtime has no cached copies.
    let state = f.0.join("home/.shine");
    fs::rename(f.0.join("state"), &state).unwrap();
    fs::rename(state.join("presets"), state.join("overlay")).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='overlay'\n",
    )
    .unwrap();
    let manifest = state.join("app-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    let out = f
        .implicit_home()
        .env("NO_COLOR", "1")
        .args(["upgrade", "--skip-admin", "--yes"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("preset cache updated") && text.contains("1 skipped"),
        "{text}"
    );
    assert!(!text.contains("No changes applied") && !text.contains("Nothing to upgrade."));
    assert_eq!(
        fs::read(state.join("presets/app/notes/data")).unwrap(),
        b"managed"
    );
    assert!(!state.join("presets/app/protected").exists());
    assert_eq!(fs::read(f.0.join("home/notes/data")).unwrap(), b"managed");
    assert_eq!(fs::read(protected).unwrap(), b"managed");
    assert_eq!(fs::read(manifest).unwrap(), before);
}

#[cfg(unix)]
fn assert_admin_refusal(f: &Fixture, args: &[&str]) -> Output {
    // Non-interactive, with no sudo on PATH even if the host has a cached session.
    let out = f
        .command()
        .env("PATH", f.0.join("empty-path"))
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("administrator permission was not granted"),
        "{out:?}"
    );
    assert_occurrences(&err, "--skip-admin", 1);
    assert!(
        err.contains("same command") && !err.contains("shine upgrade --skip-admin"),
        "{err}"
    );
    out
}

#[cfg(unix)]
#[test]
fn upgrade_admin_refusal_preserves_target_and_reports_one_retry_hint() {
    if !shine_core::runtime::RealHost::needs_unix_elevation() {
        return;
    }
    let f = Fixture::new();
    let protected = stage_protected_app_upgrade(&f);
    assert_admin_refusal(&f, &["upgrade", "app/protected", "--yes"]);
    assert_eq!(fs::read(protected).unwrap(), b"managed");
}

#[cfg(target_os = "macos")]
#[test]
fn sys_admin_refusal_reports_one_retry_hint_through_both_routes() {
    if !shine_core::runtime::RealHost::needs_unix_elevation() {
        return;
    }
    // Avoid colliding with an existing resolver on the host.
    let f = sys_output_for_domain(&format!("{}.invalid", uuid::Uuid::new_v4()));
    write_sys_query_records(&f, &[("macos", "plain", true)]);
    let receipt = f.0.join("state/sys-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    for args in [
        ["sys", "refresh", "--yes"],
        ["upgrade", "sys/plain", "--yes"],
    ] {
        assert_admin_refusal(&f, &args);
        assert_eq!(fs::read(&receipt).unwrap(), before);
    }
    let notes = stage_app_upgrade(&f, "notes");
    let meta = f.0.join("state/presets/app/notes/shine.toml");
    let base = fs::read_to_string(&meta).unwrap();
    fs::write(meta, base + "restart_hint=\"Restart Notes\\nnow\"\n").unwrap();
    let out = assert_admin_refusal(&f, &["upgrade", "--yes"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("App changes were kept"), "{err}");
    assert_occurrences(&err, "Restart Notes", 1);
    assert!(err.contains(r"Restart Notes\nnow"), "{err}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Restart Notes"));
    assert_eq!(fs::read(notes).unwrap(), b"updated");
    assert_eq!(fs::read(receipt).unwrap(), before);
}

#[test]
fn upgrade_skipping_all_app_changes_reports_the_skip_without_entering_apply() {
    let f = Fixture::new();
    stage_protected_app_upgrade(&f);
    let state = f.0.join("state");
    let legacy = state.join("presets/app/legacy");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("config"), "# shine-dest: ~/old/config\n").unwrap();
    remove_lifecycle_locks(&state);
    let before = upgrade_tree_state(&f.0);
    let check = |text: &str, aggregate: bool| {
        assert_occurrences(text, "legacy_metadata", usize::from(aggregate));
        assert_occurrences(text, "Skip app/protected (administrator required)", 1);
        assert!(
            text.contains("No changes applied")
                && text.contains("1 skipped")
                && !text.contains("Nothing to upgrade."),
            "{text}"
        );
        assert_eq!(upgrade_tree_state(&f.0), before);
    };
    for args in [
        &["upgrade", "--skip-admin"][..],
        &["upgrade", "app/protected", "--skip-admin", "--yes"],
        &["upgrade", "--skip-admin", "--pull"],
        &["upgrade", "app/protected", "--skip-admin", "--pull"],
    ] {
        let out = f.run_expect_code(args, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            text.contains("Nothing to pull."),
            args.contains(&"--pull"),
            "{text}"
        );
        check(&text, !args.contains(&"app/protected"));
    }
    #[cfg(unix)]
    {
        let mut cmd = f.command();
        cmd.args(["upgrade", "--skip-admin", "--review-keys"]);
        let (status, text, _) = run_terminal_review(cmd, false, |_| None);
        assert!(
            status.success() && !text.contains("Apply this upgrade?"),
            "{text}"
        );
        check(&text, true);
    }
}

#[track_caller]
fn assert_manifest_error(f: &Fixture, domain: &str, args: &[&str]) -> String {
    let before = upgrade_tree_state(&f.0);
    let out = f.run_expect_code(args, 1);
    let err = String::from_utf8_lossy(&out.stderr);
    let text = String::from_utf8(out.stdout).unwrap();
    let expected = format!("failed to parse {domain} manifest (contents omitted)");
    assert!(
        err.contains(&expected)
            && !err.contains("PRIVATE_CANARY")
            && !text.contains("PRIVATE_CANARY"),
        "{args:?}: {err} {text}"
    );
    assert_eq!(upgrade_tree_state(&f.0), before, "{args:?}");
    text
}

#[test]
fn manifest_parse_errors_omit_source_text_in_queries_and_plans() {
    for domain in ["app", "sys"] {
        let f = app_capability_completion_fixture();
        f.cache_stable_version("state");
        let state = f.0.join("state");
        fs::create_dir(state.join("bin")).unwrap();
        fs::write(state.join("config.toml"), "schema_version=3\n").unwrap();
        let manifest = state.join(format!("{domain}-manifest.toml"));
        fs::write(manifest, "entries = ['PRIVATE_CANARY'").unwrap();
        let check = |args: &[&str]| assert_manifest_error(&f, domain, args);
        check(&["list"]);
        check(&["update"]);
        check(&["upgrade"]);
        if domain == "app" {
            check(&["app", "info", "demo"]);
            check(&["app", "refresh", "demo"]);
            check(&["update", "app/demo"]);
            check(&["upgrade", "app/demo"]);
            check(&["info", "app/demo"]);
        } else {
            check(&["sys", "list"]);
            check(&["sys", "info", "plain"]);
            check(&["sys", "refresh", "--dry-run"]);
            check(&["upgrade", "sys/plain"]);
            check(&["upgrade", "sys/plain", "--skip-admin"]);
        }
    }
}

#[test]
fn skipped_app_upgrade_does_not_hide_a_failed_shell_review() {
    let f = Fixture::new();
    stage_protected_app_upgrade(&f);
    let state = f.0.join("state");
    remove_lifecycle_locks(&state);
    fs::write(
        state.join("shell-manifest.toml"),
        "entries = ['PRIVATE_CANARY'",
    )
    .unwrap();
    let text = assert_manifest_error(&f, "shell", &["upgrade", "--skip-admin", "--yes"]);
    assert!(
        text.contains("Skip app/protected")
            && !text.contains("Nothing to upgrade.")
            && !text.contains("No changes applied"),
        "{text}"
    );
}

#[test]
fn skip_admin_refuses_to_drop_an_invalid_app_receipt_during_selection() {
    let f = Fixture::new();
    let protected = stage_protected_app_upgrade(&f);
    let manifest = f.0.join("state/app-manifest.toml");
    let single = fs::read(&manifest).unwrap();
    stage_app_upgrade(&f, "notes");
    let stale = protected.with_file_name("stale");
    fs::rename(protected, &stale).unwrap();
    // Even an actionable sibling must not make a partial inventory safe to apply.
    for bytes in [single, fs::read(&manifest).unwrap()] {
        let mut records: shine_core::install::AppManifest = toml::from_slice(&bytes).unwrap();
        let invalid = records
            .entries
            .iter_mut()
            .find(|entry| entry.source == "app/protected/content")
            .unwrap();
        invalid.source = "app/protected/".into();
        invalid.destination = stale.clone();
        fs::write(&manifest, toml::to_string(&records).unwrap()).unwrap();
        let before = upgrade_tree_state(&f.0);
        for args in [
            &["upgrade", "--skip-admin"][..],
            &["upgrade", "--skip-admin", "--pull"],
            &["upgrade", "--skip-admin", "--yes"],
        ] {
            let out = f.run_expect_code(args, 1);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("Cannot determine installed App categories"),
                "{out:?}"
            );
            assert_eq!(upgrade_tree_state(&f.0), before);
        }
    }
}

#[test]
fn skip_admin_preserves_modified_stale_json_without_receipt_changes() {
    let f = Fixture::new();
    let protected = stage_protected_app_upgrade(&f);
    let dest = install_demo_with_key_a(&f);
    fs::rename(f.0.join("state/presets/app/demo"), f.0.join("removed")).unwrap();
    let manifest = f.0.join("state/app-manifest.toml");
    let original = fs::read(&manifest).unwrap();
    let prune = ["upgrade", "--skip-admin", "--prune-stale"];
    for contents in [r#"{"mine":true}"#, "invalid JSON", r#"{"a":9}"#] {
        fs::write(&dest, contents).unwrap();
        let out = f.run_expect_code(&prune, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("user-modified (kept)") && !text.contains("preset updated"),
            "{text}"
        );
        assert_eq!(fs::read(&dest).unwrap(), contents.as_bytes());
        assert_eq!(fs::read(&manifest).unwrap(), original);
        assert!(!f.0.join("state/app-operation-journal.toml").exists());
    }
    let managed = br#"{"a":1,"mine":true}"#;
    fs::write(&dest, managed).unwrap();
    let denied = f.run_expect_code(&prune, 1);
    assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
    assert_eq!(fs::read(&dest).unwrap(), managed);
    assert_eq!(fs::read(&manifest).unwrap(), original);
    let out = f.run_expect_code(&["upgrade", "--skip-admin", "--prune-stale", "--yes"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("removed stale managed settings"));
    let kept: serde_json::Value = serde_json::from_slice(&fs::read(dest).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({"mine":true}));
    let after = fs::read_to_string(manifest).unwrap();
    assert!(!after.contains("app/demo/data"));
    assert_eq!(fs::read(protected).unwrap(), b"managed");
}

#[test]
fn skip_admin_applies_app_schema_changes_in_either_category_order() {
    // Exercise both the former name order and the aggregate's actual receipt order.
    for name in ["alpha", "notes"] {
        let f = Fixture::new();
        let protected = stage_protected_app_upgrade(&f);
        let (sibling, dest) = if name == "alpha" {
            (stage_app_upgrade(&f, name), install_demo_with_key_a(&f))
        } else {
            let dest = install_demo_with_key_a(&f);
            (stage_app_upgrade(&f, name), dest)
        };
        let sibling_source = format!("app/{name}/content");
        let source = f.0.join("state/presets").join(&sibling_source);
        let original = app_receipts(&f);
        configure_app_json_keys(&f, &["b"]);
        let initial = serde_json::json!({"a":1,"b":null});
        fs::write(&dest, initial.to_string()).unwrap();
        let check = |args: &[&str], version, data: &[u8]| {
            let out = f.run_expect_code(args, 0);
            let text = String::from_utf8_lossy(&out.stdout);
            assert_occurrences(&text, "Skip app/protected", 1);
            let manifest = app_receipts(&f);
            assert_eq!(manifest.schema_version, version);
            assert_app_receipt_kept(&original, &manifest, "app/protected/content");
            let entry = manifest.find_by_source(&sibling_source).unwrap();
            assert_eq!(entry.content_hash, shine_core::install::hash_content(data));
            let demo = manifest.find_by_source("app/demo/data");
            assert_eq!(demo.is_some(), version == 3);
            assert_eq!(fs::read(&protected).unwrap(), b"managed");
            assert_eq!(fs::read(&sibling).unwrap(), data);
            if version == 2 {
                assert!(text.contains("removed stale installation record"), "{text}");
            }
        };
        check(&["upgrade", "--skip-admin", "--yes"], 3, b"updated");
        let kept: serde_json::Value = serde_json::from_slice(&fs::read(&dest).unwrap()).unwrap();
        assert_eq!(kept, initial);
        fs::rename(f.0.join("state/presets/app/demo"), f.0.join("removed")).unwrap();
        fs::write(source, "again").unwrap();
        let edited = b"{   \"b\": null }";
        fs::write(&dest, edited).unwrap();
        let prune = ["upgrade", "--skip-admin", "--prune-stale", "--yes"];
        check(&prune, 2, b"again");
        assert_eq!(fs::read(dest).unwrap(), edited);
    }
}

#[test]
fn skip_admin_keeps_retired_app_receipts_in_batch_review_and_pruning() {
    let f = Fixture::new();
    write_app_fixture(&f, "protected", "protected", &["old"]);
    f.run_expect_code(&["install", "app/protected", "--yes"], 0);
    let protected = stage_protected_app_upgrade(&f);
    let notes = stage_app_upgrade(&f, "notes");
    let inactive = write_app_fixture(&f, "inactive", "inactive", &["old"]);
    f.run_expect_code(&["install", "app/inactive", "--yes"], 0);
    let other = if cfg!(windows) { "macos" } else { "windows" };
    fs::write(
        inactive,
        format!("metadata_schema_version=2\ndest={{{other}='~/inactive'}}\n"),
    )
    .unwrap();
    let inactive = f.0.join("home/inactive/old");
    let meta = write_app_fixture(&f, "retired", "retired", &["old", "edited"]);
    f.run_expect_code(&["install", "app/retired", "--yes"], 0);
    fs::rename(meta.parent().unwrap(), f.0.join("removed")).unwrap();
    let old = f.0.join("home/retired/old");
    let edited = f.0.join("home/retired/edited");
    fs::write(&edited, b"personal").unwrap();
    let receipts = || fs::read_to_string(f.0.join("state/app-manifest.toml")).unwrap();
    let original = receipts();
    let reject = |args: &[&str]| {
        let out = f.run_expect_code(args, 1);
        assert!(String::from_utf8_lossy(&out.stderr).contains("preset category not found"));
        assert_eq!(receipts(), original);
        assert_eq!(fs::read(&notes).unwrap(), b"managed");
        assert_eq!(fs::read(&old).unwrap(), b"managed");
    };
    let mut args = vec!["upgrade", "app/retired", "--skip-admin", "--yes"];
    reject(&args);
    args.push("--prune-stale");
    reject(&args);
    args[1] = "app/inactive";
    reject(&args);
    let out = f.run_expect_code(&["upgrade", "--skip-admin", "--yes"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("app/retired"));
    assert_eq!(fs::read(notes).unwrap(), b"updated");
    assert_eq!(fs::read(&old).unwrap(), b"managed");
    let saved = receipts();
    assert!(saved.contains("app/retired/old") && saved.contains("app/inactive/old"));
    assert_eq!(fs::read(&inactive).unwrap(), b"managed");

    let denied = f.run_expect_code(&["upgrade", "--skip-admin", "--prune-stale"], 1);
    assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
    assert_eq!(receipts(), saved);
    assert_eq!(fs::read(&edited).unwrap(), b"personal");
    assert_eq!(fs::read(&old).unwrap(), b"managed");
    f.run_expect_code(&["upgrade", "--skip-admin", "--prune-stale", "--yes"], 0);
    assert!(!old.exists() && !inactive.exists());
    assert_eq!(fs::read(edited).unwrap(), b"personal");
    assert_eq!(fs::read(&protected).unwrap(), b"managed");
    assert_eq!(
        fs::read(protected.with_file_name("old")).unwrap(),
        b"managed"
    );
    let after = receipts();
    assert!(after.contains("app/protected/old"));
    assert!(!after.contains("app/inactive/old"));
    assert!(!after.contains("app/retired/old") && after.contains("app/retired/edited"));
}

#[test]
fn sys_skip_admin_mixed_app_upgrade_preserves_retired_files_and_skipped_category() {
    let f = sys_managed_fixture("~/second", "");
    seed_legacy(&f, "one", "shared");
    let old = fs::read(f.0.join("state/sys-manifest.toml")).unwrap();
    let notes = stage_app_upgrade(&f, "notes");
    let protected = stage_protected_app_upgrade(&f);
    for (args, expected) in [
        (
            &["upgrade", "app/protected", "--skip-admin", "--yes"][..],
            "managed",
        ),
        (&["upgrade", "--skip-admin", "--yes"], "updated"),
    ] {
        let out = f.run_expect_code(args, 0);
        let text = String::from_utf8_lossy(&out.stdout);
        assert_occurrences(&text, "administrator required", 1);
        assert!(text.contains("1 skipped"), "{text}");
        if !args.contains(&"app/protected") {
            assert!(text.contains("updated") && text.contains("Done"), "{text}");
        }
        assert_eq!(fs::read(&notes).unwrap(), expected.as_bytes());
        assert_eq!(fs::read(&protected).unwrap(), b"managed");
        assert_eq!(fs::read(f.0.join("state/sys-manifest.toml")).unwrap(), old);
        assert_eq!(fs::read(f.0.join("home/shared")).unwrap(), b"same bytes");
    }
}

#[test]
fn sys_disable_preserves_ambiguous_or_future_legacy_receipts() {
    let f = sys_managed_fixture("~/second", "");
    seed_legacy(&f, "one", "shared");
    let path = f.0.join("state/sys-manifest.toml");
    let original = fs::read_to_string(&path).unwrap();
    for edit in [
        original.replace("\nversion = 1", "\nversion = 99"),
        format!(
            "{original}\n[[entries]]{}",
            original.split_once("[[entries]]").unwrap().1
        ),
    ] {
        assert_ne!(edit, original);
        fs::write(&path, &edit).unwrap();
        for flag in ["--dry-run", "--yes"] {
            f.run_expect_code(&["sys", "disable", "one", flag], 1);
            assert_eq!(fs::read_to_string(&path).unwrap(), edit);
            assert_eq!(fs::read(f.0.join("home/shared")).unwrap(), b"same bytes");
        }
    }
}

#[cfg(unix)]
#[test]
fn sys_legacy_queries_and_preview_refuse_unsafe_removals() {
    for scenario in ["link", "dangling", "pending", "rollback"] {
        let f = sys_managed_fixture("~/second", "");
        seed_legacy(&f, "one", "shared");
        let path = f.0.join("home/shared");
        let mine = f.0.join("home/mine");
        let pending = f.0.join("state/sys-operation-journal.toml");
        let rollback = f.0.join("home/shared.shine.rollback");
        let receipt = f.0.join("state/sys-manifest.toml");
        let saved = fs::read(&receipt).unwrap();
        match scenario {
            "pending" => fs::write(&pending, "PRIVATE_SENTINEL").unwrap(),
            "rollback" => fs::write(&rollback, "PRIVATE_SENTINEL").unwrap(),
            _ => {
                fs::remove_file(&path).unwrap();
                if scenario == "link" {
                    fs::write(&mine, b"same bytes").unwrap();
                }
                std::os::unix::fs::symlink(&mine, &path).unwrap();
            }
        }
        for args in [
            &["sys", "list"][..],
            &["sys", "info", "one", "--diff"],
            &["info", "sys/one", "--diff"],
            &["sys", "disable", "one", "--dry-run"],
            &["sys", "disable", "one", "--yes"],
        ] {
            let before = upgrade_tree_state(&f.0);
            let out = f.run_expect_code(args, i32::from(args.contains(&"disable")));
            let text = combined_output(&out);
            assert!(
                !text.contains("PRIVATE_SENTINEL")
                    && !text.contains("would remove")
                    && !text.contains("Can remove")
                    && !text.contains("Can clear"),
                "{scenario} {args:?}: {text}"
            );
            if !args.contains(&"--yes") {
                assert_eq!(before, upgrade_tree_state(&f.0));
            }
            assert_eq!(fs::read(&receipt).unwrap(), saved);
            match scenario {
                "pending" => assert_eq!(fs::read(&pending).unwrap(), b"PRIVATE_SENTINEL"),
                "rollback" => assert_eq!(fs::read(&rollback).unwrap(), b"PRIVATE_SENTINEL"),
                _ => {
                    assert_eq!(fs::read_link(&path).unwrap(), mine);
                    assert_eq!(mine.exists(), scenario == "link");
                }
            }
        }
    }
}

#[test]
fn sys_disable_never_clears_a_same_id_software_intent() {
    let f = sys_managed_fixture("~/second", "");
    seed_legacy(&f, "one", "shared");
    fs::remove_file(f.0.join("home/shared")).unwrap();
    let path = f.0.join("state/sys-manifest.toml");
    let mut manifest =
        shine_core::runtime::SysRunManifest::parse(&fs::read(&path).unwrap()).unwrap();
    let mut software = manifest.entries[0].clone();
    software.managed = false;
    software.profile_enabled = true;
    software.receipt = None;
    manifest.entries.push(software);
    for _ in 0..2 {
        let before = toml::to_string(&manifest).unwrap();
        fs::write(&path, &before).unwrap();
        for args in [
            &["sys", "list"][..],
            &["sys", "info", "one", "--diff"],
            &["info", "sys/one", "--diff"],
            &["sys", "disable", "one", "--dry-run"],
            &["sys", "disable", "one", "--yes"],
        ] {
            let out = f.run_expect_code(args, i32::from(!args.contains(&"list")));
            let text = combined_output(&out);
            assert!(
                text.contains("Conflicting Sys installation records")
                    && !text.contains("Can clear"),
                "{args:?}: {text}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        }
        manifest.entries.reverse();
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_profile_conflicting_records_block_generation_before_schema_commit() {
    let (f, _) = sys_shell_selection_fixture().await;
    f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
    seed_legacy(&f, "zsh-only", "old");
    let path = f.0.join("state/sys-manifest.toml");
    let mut records =
        shine_core::runtime::SysRunManifest::parse(&fs::read(&path).unwrap()).unwrap();
    let config = f.0.join("state/config.toml");
    let post = f.0.join("home/.shine/profile/macos-sys.post.sh");
    fs::write(&post, b"original").unwrap();
    for _ in 0..2 {
        let saved = toml::to_string(&records).unwrap();
        fs::write(&path, &saved).unwrap();
        for args in [
            &["sys", "refresh", "--diff"][..],
            &["sys", "refresh", "--yes"],
            &["upgrade", "--yes"],
            &["state", "migrate", "--dry-run"],
            &["state", "migrate", "--yes"],
        ] {
            let version = if args[0] == "state" { 2 } else { 3 };
            let before = format!("schema_version={version}\n");
            fs::write(&config, &before).unwrap();
            let out = f.run_expect_code(args, 1);
            assert_stderr_contains(&out, "Conflicting Sys installation records");
            assert_eq!(fs::read(&post).unwrap(), b"original");
            assert_eq!(fs::read_to_string(&config).unwrap(), before);
            assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        }
        records.entries.reverse();
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sys_disable_saved_software_when_id_becomes_a_retired_driver() {
    for detached in [false, true] {
        let (f, _) = sys_shell_selection_fixture().await;
        f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 0);
        if detached {
            f.run_expect_code(&["sys", "detach", "--yes"], 0);
        }
        fs::write(f.0.join("state/presets/sys/macos/shine.toml"),"version=2\n[[items]]\nid='zsh-only'\nlabel='Old'\nmode='managed'\ndriver='managed-file'\n").unwrap();
        let path = f.0.join("state/sys-manifest.toml");
        let before = fs::read(&path).unwrap();
        f.run_expect_code(&["sys", "enable", "zsh-only", "--yes"], 1);
        f.run_expect_code(&["sys", "disable", "zsh-only", "--dry-run"], 0);
        assert_eq!(fs::read(&path).unwrap(), before);
        f.run_expect_code(&["sys", "disable", "zsh-only", "--yes"], 0);
        assert!(
            !shine_core::runtime::SysRunManifest::parse(&fs::read(&path).unwrap())
                .unwrap()
                .entries[0]
                .profile_enabled
        );
        assert!(!f.0.join("home/.shine/profile/macos-sys.post.sh").exists());
    }
}

#[tokio::test]
async fn sys_future_version_is_not_a_legacy_dispatcher() {
    let (f, os) = sys_shell_selection_fixture().await;
    fs::write(
        f.0.join("state/presets/sys").join(os).join("shine.toml"),
        "version=3\n",
    )
    .unwrap();
    for args in [&["update"][..], &["upgrade", "--yes"]] {
        let out = f.run_expect_code(args, 1);
        let text = combined_output(&out);
        let message = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            !message.contains("sys_v1") && message.contains("sys preset version 3"),
            "{text}"
        );
        assert_eq!(
            message.matches("Check your preset configuration").count(),
            1,
            "{text}"
        );
    }
}
