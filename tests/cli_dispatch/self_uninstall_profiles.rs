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
        let snapshot =
            || ["state", "home", "tmp"].map(|dir| upgrade_tree_state(&self.fixture.0.join(dir)));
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
            .filter(|line| line.starts_with("Shell profile (") && line.ends_with("): would remove"))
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
fn uninstall_rechecks_both_build_digest_and_file_identity_after_preview() {
    let install = Installation::new();
    let receipt = install.state.join("self-installed.json");
    let original = fs::read(&receipt).unwrap();
    let preview = || install.run(FISH.0, &["self", "uninstall", "--dry-run"]);
    let refused = |reason| {
        let before = upgrade_tree_state(&install.state);
        let out = install
            .command(&install.copy, FISH.0)
            .args(["self", "uninstall", "--yes"])
            .output()
            .unwrap();
        assert_uninstall_error(&out, reason);
        assert!(out.stdout.is_empty(), "{out:?}");
        assert!(install.copy.is_file());
        assert_eq!(upgrade_tree_state(&install.state), before);
    };

    preview();
    let mut changed: serde_json::Value = serde_json::from_slice(&original).unwrap();
    changed["copies"][0]["digest"] = "0".repeat(64).into();
    fs::write(&receipt, serde_json::to_vec(&changed).unwrap()).unwrap();
    refused("differs from this Shine build");
    fs::write(&receipt, original).unwrap();

    preview();
    // Keep the original inode live so the byte-identical replacement cannot reuse it.
    let saved = install.fixture.0.join("original");
    fs::rename(&install.copy, &saved).unwrap();
    fs::copy(&saved, &install.copy).unwrap();
    refused("installed program changed; preserving");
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
        assert_uninstall_error(&out, "lifecycle lock changed; retry");
        assert!(install.copy.is_file(), "{out:?}");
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
        let expected = match change {
            Change::EditScript => "differs from the generated script",
            Change::RecordedCopy => "configuration changed",
            Change::PathCopy => "shared Shell installation changed during review",
        };
        assert_uninstall_error(&out, expected);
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
