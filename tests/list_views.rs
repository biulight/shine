//! Process contracts for list/update/status, also runnable against the pre-refactor binary.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
#[path = "support/windows_tools.rs"]
mod windows_tools;

#[cfg(windows)]
#[test]
fn isolated_windows_path_keeps_native_tools_and_omits_mise_shims() {
    let path = r"C:\local\Mise\Shims\;C:\bin;C:\mise\installs\bun\1.4.4\bin;C:\other\shims";
    let mut command = Command::new("unused");
    command.env("PATH", path);
    windows_tools::isolate_path(&mut command);
    let expected = r"C:\bin;C:\mise\installs\bun\1.4.4\bin;C:\other\shims";
    assert_eq!(
        command.get_envs().next().unwrap().1,
        Some(expected.as_ref())
    );
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("shine-list-{}", uuid::Uuid::new_v4()));
        for path in [
            "home/AppData/Roaming",
            "home/AppData/Local",
            "state/presets/app",
            "state/presets/shell",
            "tmp",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        fs::write(
            root.join("state/config.toml"),
            "schema_version = 3\n[env]\nENABLE = '1'\n",
        )
        .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        fs::write(
            root.join("state/update-check.json"),
            format!("{{\"latest_version\":\"2.14.2\",\"checked_at_unix_secs\":{now}}}"),
        )
        .unwrap();
        Self(root)
    }
    const TOOL_SCRIPT: &str = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };

    fn write_shell_tool(&self, category: &str, contents: &str) -> PathBuf {
        let preset = self.0.join("state/presets/shell").join(category);
        fs::create_dir_all(&preset).unwrap();
        let script = Self::TOOL_SCRIPT;
        fs::write(
            preset.join("shine.toml"),
            format!("[[files]]\nsource = '{script}'\ntarget = 'tool'\n"),
        )
        .unwrap();
        fs::write(preset.join(script), contents).unwrap();
        preset
    }

    fn installed_app_with_generator() -> Self {
        let fixture = Self::new();
        fixture.app(false);
        success(&fixture.run(&["app", "install", "demo", "--yes"]));
        fixture.app(true);
        fixture
    }

    fn app_manifest_bytes(&self) -> Vec<u8> {
        fs::read(self.0.join("state/app-manifest.toml")).unwrap()
    }

    #[track_caller]
    fn assert_manual_app_unchanged(&self, manifest: &[u8], metadata: &str) {
        assert_eq!(self.app_manifest_bytes(), manifest);
        assert_eq!(
            fs::read_to_string(self.0.join("destination/manual.txt")).unwrap(),
            "manual-v1\n"
        );
        assert_eq!(
            fs::read_to_string(self.0.join("state/presets/app/demo/shine.toml")).unwrap(),
            metadata
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command.args(args);
        self.run_command(command)
    }
    #[track_caller]
    fn run_stdout(&self, args: &[&str]) -> String {
        let output = self.run(args);
        success(&output);
        stdout(&output)
    }
    fn run_implicit(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        self.configure_command(&mut command)
            .env_remove("SUDO_USER")
            .env_remove("SHINE_CONFIG_DIR")
            .args(args)
            .output()
            .unwrap()
    }
    fn run_command(&self, mut command: Command) -> Output {
        self.configure_command(&mut command).output().unwrap()
    }
    fn configure_command<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        #[cfg(windows)]
        windows_tools::isolate_path(command);
        // Share the real operation lock across this fixture's commands only.
        let temp = self.0.join("tmp");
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
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
    }
    fn app(&self, generated: bool) {
        let preset = self.0.join("state/presets/app/demo");
        fs::create_dir_all(&preset).unwrap();
        let destination = self.0.join("destination");
        // Rust's quoted path escaping also forms a TOML basic string on supported hosts.
        fs::write(preset.join("shine.toml"), format!("metadata_schema_version = 2\ndest = {:?}\nlist_mode = 'files'\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\nfilesystem = [{{ access = ['write'], base = 'absolute', path = {:?} }}]\n[[files]]\nsource = 'config.txt'\n[[files]]\nsource = 'manual.txt'\n{}", destination.to_str().unwrap(), self.0.join("generator-ran").to_str().unwrap(), if generated { "generator = { script = 'generate.ts', runtime = 'bun', when_env = 'ENABLE', env = [{ source = 'ENABLE', sensitivity = 'plain' }], auto = false }\n" } else { "" })).unwrap();
        fs::write(preset.join("config.txt"), "static-v1\n").unwrap();
        fs::write(preset.join("manual.txt"), "manual-v1\n").unwrap();
        fs::write(
            preset.join("generate.ts"),
            format!(
                "await Bun.write({:?}, 'ran'); console.log('manual-v2');\n",
                self.0.join("generator-ran").to_str().unwrap()
            ),
        )
        .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[track_caller]
fn success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn wrong_targets_suggest_inspection_without_installing() {
    let f = Fixture::new();
    f.app(false);
    for (args, hint) in [
        (
            &["install", "sys/fzf", "--dry-run"][..],
            "shine sys info fzf",
        ),
        (&["update", "sys/fzf"], "shine sys info --diff fzf"),
        (&["install", "absent", "--dry-run"], "shine info <COMMAND>"),
        (
            &["app", "install", "app/demo", "--dry-run"],
            "shine app info demo",
        ),
    ] {
        let out = f.run(args);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(hint),
            "{args:?} {out:?}"
        );
    }
    assert!(!f.0.join("state/app-manifest.toml").exists());
}

#[test]
fn app_operation_lock_is_private_to_each_fixture() {
    let first = Fixture::new();
    let second = Fixture::new();
    first.app(false);
    second.app(false);

    success(&first.run(&["app", "install", "demo", "--yes"]));
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .open(first.0.join("tmp/shine-admin.lockfile"))
        .expect("App install must use the fixture's temporary directory");
    lock.try_lock().unwrap();
    success(&second.run(&["app", "install", "demo", "--yes"]));
    assert!(second.0.join("tmp/shine-admin.lockfile").is_file());
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn hint<'a>(text: &'a str, prefix: &str, suffix: &str) -> &'a str {
    text.lines()
        .find_map(|line| line.split_once(prefix)?.1.strip_suffix(suffix))
        .unwrap_or_else(|| panic!("missing hint {prefix:?} in {text}"))
}

fn assert_hint_argv(command: &str, expected: &[&str]) {
    use clap::Parser;
    // Parse the suggested command without invoking Shine or any Preset code.
    #[cfg(unix)]
    let parsed = Command::new("/bin/sh")
        .args(["-c", &format!("set -- {command}; printf '%s\\0' \"$@\"")])
        .output()
        .unwrap();
    #[cfg(windows)]
    let parsed = {
        // A PowerShell function consumes `--`; use a native executable like the real CLI.
        static PROBE: std::sync::LazyLock<Fixture> = std::sync::LazyLock::new(|| {
            let fixture = Fixture::new();
            let source = fixture.0.join("argv.rs");
            fs::write(
                &source,
                r#"fn main() {
                    for arg in std::iter::once("shine".to_owned()).chain(std::env::args().skip(1)) {
                        for byte in arg.bytes() { print!("{byte:02x}"); }
                        println!();
                    }
                }"#,
            )
            .unwrap();
            let build = Command::new("rustc")
                .arg(&source)
                .arg("-o")
                .arg(fixture.0.join("shine.exe"))
                .output()
                .unwrap();
            success(&build);
            fixture
        });
        let mut paths = vec![PROBE.0.clone()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", command])
            .current_dir(&PROBE.0)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .output()
            .unwrap()
    };
    success(&parsed);
    assert!(parsed.stderr.is_empty(), "{parsed:?}");
    #[cfg(unix)]
    assert_eq!(
        parsed.stdout,
        format!("{}\0", expected.join("\0")).as_bytes()
    );
    #[cfg(windows)]
    assert_eq!(
        String::from_utf8(parsed.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|arg| arg
                .bytes()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>())
            .collect::<Vec<_>>()
    );
    cli::commands::Cli::try_parse_from(expected).unwrap();
}

const LINE_ENDING_DIFFS: &[(&str, &str, &str)] = &[
    (
        "head\r\nold\r\nend\r\n",
        "head\nnew\nend\n",
        "@@ -1,3 +1,3 @@\n head\n-old\n+new\n end\n",
    ),
    ("same\r\n", "same\n", "Only line endings differ.\n"),
    (
        "head\nold\rtail\r",
        "head\nnew\rtail\r",
        "@@ -1,2 +1,2 @@\n head\n-old\\rtail\\r\n\\ No newline at end of file\n+new\\rtail\\r\n\\ No newline at end of file\n",
    ),
    (
        "head\r\nend\n",
        "head\nend\r\n",
        "@@ -1,2 +1,2 @@\n-head\\r\n-end\n+head\n+end\\r\n",
    ),
];

#[test]
fn app_diff_previews_preserve_byte_status_and_files_across_line_endings() {
    for &(current, expected, fragment) in LINE_ENDING_DIFFS {
        let fixture = Fixture::new();
        let preset = fixture.0.join("state/presets/app/demo");
        let destination_dir = fixture.0.join("destination");
        fs::create_dir_all(&preset).unwrap();
        fs::create_dir_all(&destination_dir).unwrap();
        let metadata = format!(
            "metadata_schema_version=2\ndest={:?}\n[[files]]\nsource='config.txt'\n",
            destination_dir.to_str().unwrap()
        );
        fs::write(preset.join("shine.toml"), &metadata).unwrap();
        fs::write(preset.join("config.txt"), expected).unwrap();
        let destination = destination_dir.join("config.txt");
        fs::write(&destination, current).unwrap();
        let receipt = format!(
            "schema_version=1\n[[entries]]\nsource='app/demo/config.txt'\ndestination={:?}\ncontent_hash={}\n",
            destination.to_str().unwrap(),
            shine_core::install::hash_content(current.as_bytes())
        );
        let state = fixture.0.join("state");
        fs::write(state.join("app-manifest.toml"), &receipt).unwrap();
        let config = fs::read(state.join("config.toml")).unwrap();
        for args in [
            vec!["app", "info", "demo", "--diff"],
            vec!["info", "app/demo", "--diff"],
            vec!["update", "app/demo", "--diff"],
            vec!["update", "--diff"],
        ] {
            let output = fixture.run(&args);
            success(&output);
            assert!(output.stderr.is_empty(), "{output:?}");
            let text = stdout(&output);
            assert!(text.contains(fragment), "{args:?}: {text:?}");
            // Even an EOL-only source update remains a real byte-level update.
            assert!(text.contains("update available"), "{text:?}");
            assert!(
                text.chars().all(|ch| !ch.is_control() || ch == '\n'),
                "{text:?}"
            );
            if fragment.starts_with("Only") {
                assert!(text.contains("current CRLF, expected LF (displayed as LF)"));
                assert!(!text.contains("@@ "), "{text:?}");
            }
            assert_eq!(fs::read(&destination).unwrap(), current.as_bytes());
            assert_eq!(
                fs::read(preset.join("config.txt")).unwrap(),
                expected.as_bytes()
            );
            assert_eq!(
                fs::read_to_string(preset.join("shine.toml")).unwrap(),
                metadata
            );
            assert_eq!(
                fs::read_to_string(state.join("app-manifest.toml")).unwrap(),
                receipt
            );
            assert_eq!(fs::read(state.join("config.toml")).unwrap(), config);
            for absent in ["trust.toml", "shell-manifest.toml", "installed", "rendered"] {
                assert!(!state.join(absent).exists(), "unexpected {absent}");
            }
        }
    }
}

#[test]
fn shell_snapshot_diffs_follow_all_selected_commands_in_each_category() {
    let fixture = Fixture::new();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    for category in ["alpha", "beta", "current"] {
        let preset = fixture.0.join("state/presets/shell").join(category);
        fs::create_dir_all(&preset).unwrap();
        // Metadata order differs from command order; both aliases share the snapshot.
        let metadata = format!(
            "metadata_schema_version=2\ndescription='before'\n[[files]]\nsource='{script}'\ntarget='{category}-second'\n[[files]]\nsource='{script}'\ntarget='{category}-first'\n"
        );
        fs::write(preset.join("shine.toml"), &metadata).unwrap();
        fs::write(preset.join(script), "# Never executed\n").unwrap();
        for command in ["first", "second"] {
            success(&fixture.run(&[
                "trust",
                "grant",
                &format!("shell/{category}/{category}-{command}"),
                "--yes",
            ]));
        }
        success(&fixture.run(&["shell", "install", category, "--yes"]));
        if category != "current" {
            fs::write(
                preset.join("shine.toml"),
                metadata.replace("before", "after"),
            )
            .unwrap();
        }
    }

    for args in [
        vec!["update", "shell/alpha"],
        vec!["update", "shell/alpha", "--diff"],
        vec!["update", "shell/alpha", "--verbose"],
        vec!["update", "shell/alpha", "--verbose", "--diff"],
        vec!["update", "shell/alpha/alpha-second", "--diff"],
        vec!["update", "--diff"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let text = fixture.run_stdout(&args);
        let targeted = args.iter().any(|arg| arg.starts_with("shell/alpha"));
        let single = args.contains(&"shell/alpha/alpha-second");
        let categories: &[&str] = if targeted {
            &["alpha"]
        } else {
            &["alpha", "beta"]
        };
        let mut previous_end = 0;
        for category in categories {
            let heading = format!("Category snapshot: shell/{category}");
            assert_eq!(text.matches(&heading).count(), 1, "{args:?}: {text}");
            let snapshot = text.find(&heading).unwrap();
            let commands: &[&str] = if single {
                &["second"]
            } else {
                &["first", "second"]
            };
            for command in commands {
                let row = text
                    .find(&format!("  ↑  {category}/{category}-{command} "))
                    .unwrap();
                assert!(previous_end < row && row < snapshot, "{args:?}: {text}");
                let detail = text[row..].find("content: unchanged").unwrap() + row;
                assert!(detail < snapshot, "{args:?}: {text}");
                previous_end = row;
            }
            let diff = text
                .find(&format!("+++ expected: shell/{category}/shine.toml"))
                .unwrap();
            assert!(snapshot < diff, "{args:?}: {text}");
            previous_end = diff;
        }
        if targeted {
            assert!(!text.contains("beta/beta-first"), "{text}");
        }
        if single {
            assert!(!text.contains("alpha/alpha-first"), "{text}");
        }
        assert!(!text.contains("Category snapshot: shell/current"), "{text}");
    }

    // Core appends receipt-only siblings after all active categories. Their status rows must
    // still precede their own category's diff, rather than appearing after another category.
    let metadata_path = fixture.0.join("state/presets/shell/alpha/shine.toml");
    let metadata = fs::read_to_string(&metadata_path).unwrap();
    fs::write(
        &metadata_path,
        metadata.replace(
            &format!("[[files]]\nsource='{script}'\ntarget='alpha-second'\n"),
            "",
        ),
    )
    .unwrap();
    let text = fixture.run_stdout(&["update", "--verbose", "--diff"]);
    let first = text.find("  ↑  alpha/alpha-first ").unwrap();
    let preserved = text.find("  !  alpha/alpha-second ").unwrap();
    let snapshot = text.find("Category snapshot: shell/alpha").unwrap();
    let next = text.find("  ↑  beta/beta-first ").unwrap();
    assert!(
        first < preserved && preserved < snapshot && snapshot < next,
        "{text}"
    );
    assert!(text.contains("preset missing"), "{text}");
    assert_eq!(
        text.matches("Category snapshot: shell/alpha").count(),
        1,
        "{text}"
    );
}

fn revoked_live_shell() -> (Fixture, PathBuf) {
    let f = Fixture::new();
    let state = f.0.join("state");
    fs::write(
        state.join("config.toml"),
        "schema_version=3\nexternal_shell_mode='live'\n[env]\nTOKEN='private-test-value'\n",
    )
    .unwrap();
    let preset = state.join("presets/shell/demo");
    fs::create_dir_all(&preset).unwrap();
    let metadata = preset.join("shine.toml");
    fs::write(
        &metadata,
        r#"[permission_defaults]
schema_version=2
opaque_code='unrestricted'
environment=[{name='TOKEN',sensitivity='plain'}]
[[files]]
source='tool.ts'
target='tool'
runtime='bun'
env=[{source='TOKEN',target='ALIAS',sensitivity='plain'}]
"#,
    )
    .unwrap();
    fs::write(preset.join("tool.ts"), "// Never executed\n").unwrap();
    let target = "shell/demo/tool";
    success(&f.run(&["trust", "grant", target, "--development", "--yes"]));
    success(&f.run(&["install", target, "--yes"]));
    success(&f.run(&["trust", "revoke", target]));
    (f, metadata)
}

#[test]
fn live_shell_trust_review_does_not_suggest_an_empty_upgrade() {
    let (f, _) = revoked_live_shell();
    for args in [
        &["shell", "info", "demo"][..],
        &["shell", "info", "demo/tool"],
        &["update"],
        &["update", "--diff"],
        &["update", "--verbose"],
        &["update", "--verbose", "--diff"],
        &["update", "shell/demo"],
    ] {
        let text = f.run_stdout(args);
        assert!(
            text.contains("development trust required"),
            "{args:?}: {text}"
        );
        assert!(!text.contains("shine upgrade"), "{args:?}: {text}");
        assert!(!text.contains("trust grant"), "{args:?}: {text}");
    }
    let info = f.run_stdout(&["shell", "info", "demo"]);
    assert!(
        info.contains("shine trust inspect shell/demo/tool"),
        "{info}"
    );
    let result = f.run_stdout(&["upgrade", "shell/demo"]);
    assert!(result.contains("Nothing to upgrade"), "{result}");
    assert_eq!(info, f.run_stdout(&["shell", "info", "demo"]));
}

#[test]
fn live_shell_trust_review_keeps_sibling_updates_and_independent_hints() {
    let (f, metadata) = revoked_live_shell();
    let mut spec = fs::read_to_string(&metadata).unwrap();
    spec.push_str("[[files]]\nsource='second.ts'\ntarget='second'\nruntime='bun'\nenv=[{source='TOKEN',target='SECOND',sensitivity='plain'}]\n");
    fs::write(metadata.with_file_name("second.ts"), "// Never executed\n").unwrap();
    fs::write(&metadata, &spec).unwrap();
    let sibling = "shell/demo/second";
    success(&f.run(&["trust", "grant", sibling, "--development", "--yes"]));
    success(&f.run(&["install", sibling, "--yes"]));
    fs::write(
        metadata,
        spec.replace("target='SECOND'", "target='MOVED'")
            .replace("target='ALIAS'", "target='CHANGED'"),
    )
    .unwrap();
    f.app(false);
    success(&f.run(&["install", "app/demo", "--yes"]));
    fs::write(f.0.join("state/presets/app/demo/config.txt"), "new").unwrap();
    for args in [
        &["update"][..],
        &["update", "--diff"],
        &["update", "--verbose", "--diff"],
    ] {
        let text = f.run_stdout(args);
        for expected in [
            "demo/tool",
            "development trust required",
            "demo/second",
            "update available",
            "shine upgrade app/demo",
        ] {
            assert!(text.contains(expected), "{args:?}: {text}");
        }
        assert!(
            !text.contains("shine upgrade shell/demo") && !text.contains("shine upgrade`"),
            "{args:?}: {text}"
        );
    }
    // The category summary must retain the trust review over a sibling's ordinary update.
    let summary = f.run_stdout(&["update", "--verbose"]);
    assert!(summary.contains("development trust required"), "{summary}");
    assert!(!summary.contains("shine upgrade shell/demo"), "{summary}");
    let text = f.run_stdout(&["shell", "info", "demo/second"]);
    assert!(
        text.contains("update available") && !text.contains("shine upgrade"),
        "{text}"
    );
}

#[test]
fn live_shell_trust_review_distinguishes_snapshot_grants_and_mode_changes() {
    let (f, _) = revoked_live_shell();
    let target = "shell/demo/tool";
    for granted in [false, true] {
        if granted {
            success(&f.run(&["trust", "grant", target, "--yes"]));
        }
        let text = f.run_stdout(&["trust", "inspect", target]);
        assert!(
            text.contains("--development") && text.contains("snapshot"),
            "{text}"
        );
        assert!(!text.contains("All current external code"), "{text}");
        assert!(
            f.run_stdout(&["update", target])
                .contains("development trust required")
        );
    }
    fs::write(
        f.0.join("state/config.toml"),
        "schema_version=3\nexternal_shell_mode='snapshot'\n[env]\nTOKEN='private-test-value'\n",
    )
    .unwrap();
    let preview = f.run_stdout(&["update", target]);
    assert!(preview.contains("mode: live -> snapshot"), "{preview}");
    assert!(
        preview.contains("Category snapshot: shell/demo"),
        "{preview}"
    );
    assert!(preview.contains("shell/demo/tool.ts: added"), "{preview}");
    assert!(!preview.contains("trust: legacy"), "{preview}");
    let hint = f.run_stdout(&["shell", "info", "demo"]);
    assert!(hint.contains("shine upgrade shell/demo"), "{hint}");
    success(&f.run(&["upgrade", target, "--yes"]));
    let info = f.run_stdout(&["shell", "info", "demo"]);
    assert!(!info.contains("development trust required"), "{info}");
}

#[test]
fn live_shell_trust_review_keeps_pending_environment_mapping_visible() {
    let (f, metadata) = revoked_live_shell();
    let original = fs::read_to_string(&metadata).unwrap();
    fs::write(
        metadata,
        original.replace("target='ALIAS'", "target='NEW_ALIAS'"),
    )
    .unwrap();
    let target = "shell/demo/tool";
    let receipt = f.0.join("state/shell-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    let mapping = "TOKEN=ALIAS -> TOKEN=NEW_ALIAS";
    for args in [
        &["update", target][..],
        &["update", target, "--diff"],
        &["update", "shell/demo"],
        &["update", "shell/demo", "--diff"],
        &["update", "--diff"],
        &["update", "--verbose", "--diff"],
    ] {
        let text = f.run_stdout(args);
        assert!(
            text.contains("development trust required"),
            "{args:?}: {text}"
        );
        assert!(text.contains(mapping), "{args:?}: {text}");
        assert!(!text.contains("private-test-value"), "{args:?}: {text}");
        assert!(!text.contains("No update available"), "{args:?}: {text}");
    }
    let denied = f.run(&["upgrade", target, "--yes"]);
    assert_eq!(denied.status.code(), Some(1), "{denied:?}");
    assert!(
        stdout(&denied).contains("shell_live_requires_development_trust"),
        "{denied:?}"
    );
    assert_eq!(fs::read(&receipt).unwrap(), before);
    success(&f.run(&["trust", "grant", target, "--development", "--yes"]));
    let pending = f.run_stdout(&["update", target]);
    assert!(pending.contains(mapping), "{pending}");
    assert!(!pending.contains("development trust required"), "{pending}");
    success(&f.run(&["upgrade", target, "--yes"]));
    assert_ne!(fs::read(receipt).unwrap(), before);
    assert!(
        f.run_stdout(&["update", target])
            .contains("No update available")
    );
}

#[test]
fn shell_update_diffs_explain_shared_snapshot_files_without_writing_state() {
    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    let preset = state.join("presets/shell/demo");
    let overlay = fixture.0.join("overlay/shell/demo");
    fs::create_dir_all(&preset).unwrap();
    fs::create_dir_all(&overlay).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    let metadata = format!(
        "description = 'old description'\n[[files]]\nsource = '{script}'\ntarget = 'first'\n[[files]]\nsource = '{script}'\ntarget = 'second'\n"
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(preset.join(script), "# Never executed\n").unwrap();
    fs::write(preset.join("helper.txt"), "old helper\n").unwrap();
    fs::write(preset.join("mode.txt"), "same bytes\n").unwrap();
    fs::write(preset.join("removed.txt"), "removed helper\n").unwrap();
    fs::write(preset.join("removed-empty.txt"), "").unwrap();
    for target in ["shell/demo/first", "shell/demo/second"] {
        success(&fixture.run(&["trust", "grant", target, "--yes"]));
    }
    success(&fixture.run(&["shell", "install", "demo", "--yes"]));
    let config = format!(
        "schema_version = 3\npresets_overlay_dir = {:?}\n",
        fixture.0.join("overlay").to_str().unwrap()
    );
    fs::write(state.join("config.toml"), &config).unwrap();
    // Overlay bytes must win over base bytes, including category metadata.
    fs::write(
        overlay.join("shine.toml"),
        metadata.replace("old description", "new description"),
    )
    .unwrap();
    fs::write(overlay.join("helper.txt"), "new helper\t\u{1b}\n").unwrap();
    fs::remove_file(preset.join("removed.txt")).unwrap();
    fs::remove_file(preset.join("removed-empty.txt")).unwrap();
    fs::create_dir_all(overlay.join("nested")).unwrap();
    fs::write(overlay.join("nested/helper.txt"), "nested addition\n").unwrap();
    fs::write(overlay.join("added.txt"), "added helper\n").unwrap();
    fs::write(overlay.join("empty.txt"), "").unwrap();
    fs::write(overlay.join("binary.dat"), [0, 1, 2]).unwrap();
    fs::write(overlay.join("invalid.dat"), [0xff]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(overlay.join("mode.txt"), "same bytes\n").unwrap();
        fs::set_permissions(overlay.join("mode.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(overlay.join("large.txt"), vec![b'x'; 256 * 1024 + 1]).unwrap();
    let hostile = if cfg!(unix) {
        "name\nFORGED\u{1b}.txt"
    } else {
        "unicode中文.txt"
    };
    fs::write(overlay.join(hostile), "safe content\n").unwrap();
    let protected = [
        "config.toml",
        "shell-manifest.toml",
        "trust.toml",
        "installed/shell/demo/shine.toml",
        "installed/shell/demo/helper.txt",
        "installed/shell/demo/removed.txt",
    ];
    let before = protected
        .iter()
        .map(|path| fs::read(state.join(path)).unwrap())
        .collect::<Vec<_>>();
    for args in [
        vec!["update", "demo"],
        vec!["update", "demo", "--diff"],
        vec!["update", "demo", "--verbose"],
        vec!["update", "shell/demo/first", "--diff"],
        vec!["update", "--diff"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = stdout(&output);
        assert_eq!(
            text.matches("Category snapshot: shell/demo").count(),
            1,
            "{args:?}: {text}"
        );
        for fragment in [
            "content: unchanged",
            "shell/demo/shine.toml: changed",
            "-description = 'old description'",
            "+description = 'new description'",
            "-old helper",
            "+new helper\\t\\u{1b}",
            "shell/demo/removed.txt: removed",
            "-removed helper",
            "shell/demo/added.txt: added",
            "+added helper",
            "shell/demo/empty.txt: added",
            "shell/demo/removed-empty.txt: removed",
            "nested/helper.txt: added",
            "+nested addition",
            "Content diff omitted: binary content",
            "Content diff omitted: content is not valid UTF-8",
            "Content diff omitted: inline diff limit",
        ] {
            assert!(
                text.contains(fragment),
                "{args:?}: missing {fragment:?} in {text}"
            );
        }
        assert!(!text.contains("No content differences."), "{text}");
        #[cfg(unix)]
        assert!(
            text.contains("shell/demo/mode.txt: changed\n     executable: false -> true"),
            "{text}"
        );
        assert!(
            text.chars().all(|ch| !ch.is_control() || ch == '\n'),
            "{text:?}"
        );
        assert!(!text.contains("\nFORGED"), "{text:?}");
        for (path, bytes) in protected.iter().zip(&before) {
            assert_eq!(fs::read(state.join(path)).unwrap(), *bytes);
        }
        assert!(!state.join("operations").exists());
    }
    for args in [vec!["update"], vec!["update", "--verbose"]] {
        let output = fixture.run(&args);
        success(&output);
        assert!(!stdout(&output).contains("Category snapshot:"));
    }
    #[cfg(unix)]
    {
        let outside = fixture.0.join("private.txt");
        fs::write(&outside, "PRIVATE_FILE_MUST_NOT_APPEAR\n").unwrap();
        std::os::unix::fs::symlink(&outside, state.join("installed/shell/demo/link")).unwrap();
        let output = fixture.run(&["update", "demo", "--diff"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("symbolic link"));
        assert!(!stdout(&output).contains("PRIVATE_FILE_MUST_NOT_APPEAR"));
        assert!(!stdout(&output).contains("No update available"));
        for (path, bytes) in protected.iter().zip(&before) {
            assert_eq!(fs::read(state.join(path)).unwrap(), *bytes);
        }
        assert_eq!(
            fs::read_to_string(&outside).unwrap(),
            "PRIVATE_FILE_MUST_NOT_APPEAR\n"
        );
        assert!(!state.join("operations").exists());
    }
}

#[test]
fn shell_snapshot_diffs_deduplicate_aliases_and_preserve_rendered_changes() {
    for transformed in [false, true] {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let preset = state.join("presets/shell/demo");
        fs::create_dir_all(&preset).unwrap();
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        let transforms = if transformed {
            "transforms = ['template']\n"
        } else {
            ""
        };
        let metadata = format!(
            "metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='first'\n{transforms}[[files]]\nsource='{script}'\ntarget='second'\n{transforms}"
        );
        fs::write(preset.join("shine.toml"), &metadata).unwrap();
        fs::write(preset.join(script), "# ORIGINAL @@VALUE@@\n").unwrap();
        fs::write(
            state.join("config.toml"),
            "schema_version=3\n[env]\nVALUE='before'\n",
        )
        .unwrap();
        for target in ["shell/demo/first", "shell/demo/second"] {
            success(&fixture.run(&["trust", "grant", target, "--yes"]));
        }
        success(&fixture.run(&["shell", "install", "demo", "--yes"]));
        fs::write(preset.join(script), "# MODIFIED @@VALUE@@\n").unwrap();
        fs::write(
            state.join("config.toml"),
            "schema_version=3\n[env]\nVALUE='after'\n",
        )
        .unwrap();
        let receipt = fs::read(state.join("shell-manifest.toml")).unwrap();
        let installed = fs::read(state.join("installed/shell/demo").join(script)).unwrap();
        for args in [
            vec!["update", "demo", "--diff"],
            vec!["update", "--diff"],
            vec!["update", "--verbose", "--diff"],
            vec!["update", "shell/demo/second", "--diff"],
        ] {
            let text = fixture.run_stdout(&args);
            assert_eq!(
                text.matches("+# MODIFIED @@VALUE@@").count(),
                1,
                "{args:?}: {text}"
            );
            assert_eq!(
                text.matches("+# MODIFIED after").count(),
                usize::from(transformed),
                "{args:?}: {text}"
            );
            assert_eq!(
                text.matches("Category snapshot: shell/demo").count(),
                1,
                "{text}"
            );
            let snapshot = text.find("Category snapshot: shell/demo").unwrap();
            let last_command = text.find("  ↑  demo/second ").unwrap();
            assert!(last_command < snapshot, "{args:?}: {text}");
            if transformed {
                assert!(text.find("+# MODIFIED after").unwrap() < snapshot, "{text}");
            }
            assert_eq!(
                fs::read(state.join("shell-manifest.toml")).unwrap(),
                receipt
            );
            assert_eq!(
                fs::read(state.join("installed/shell/demo").join(script)).unwrap(),
                installed
            );
        }
        if transformed {
            // With raw bytes now current, an env-only rendered update must remain visible.
            fs::write(
                state.join("installed/shell/demo").join(script),
                "# MODIFIED @@VALUE@@\n",
            )
            .unwrap();
            fs::write(
                state.join("rendered/shell/demo").join(script),
                "# MODIFIED before\n",
            )
            .unwrap();
            let output = fixture.run(&["update", "demo", "--diff"]);
            success(&output);
            let text = stdout(&output);
            assert!(!text.contains("Category snapshot:"), "{text}");
            assert_eq!(text.matches("+# MODIFIED after").count(), 1, "{text}");
            assert!(text.contains("-# MODIFIED before"), "{text}");

            // Two aliases can share a rendered path but require different output. A path-only
            // deduplication key would hide the second command's independent expected bytes.
            fs::write(preset.join(script), "\"MODIFIED @@VALUE@@\"\n").unwrap();
            let distinct = metadata.replace(
                "target='second'\ntransforms = ['template']",
                "target='second'\ntransforms = ['jsonc-to-json']",
            );
            assert_ne!(distinct, metadata);
            fs::write(preset.join("shine.toml"), distinct).unwrap();
            let text = fixture.run_stdout(&["update", "demo", "--diff"]);
            assert_eq!(text.matches("--- Diff:").count(), 2, "{text}");
            assert!(text.contains("+\"MODIFIED after\""), "{text}");
            assert!(
                text.rsplit("--- Diff:")
                    .next()
                    .unwrap()
                    .contains("-# MODIFIED before\n+\"MODIFIED @@VALUE@@\"\n"),
                "{text}"
            );
        }
    }
}

#[test]
fn shell_diff_previews_keep_snapshot_bytes_and_lf_line_structure() {
    for &(current, expected, fragment) in LINE_ENDING_DIFFS {
        let fixture = Fixture::new();
        let state = fixture.0.join("state");
        let preset = state.join("presets/shell/demo");
        let installed = state.join("installed/shell/demo");
        for path in [&preset, &installed] {
            fs::create_dir_all(path).unwrap();
        }
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        let metadata =
            format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\n");
        for path in [&preset, &installed] {
            fs::write(path.join("shine.toml"), &metadata).unwrap();
        }
        fs::write(preset.join(script), expected).unwrap();
        fs::write(installed.join(script), current).unwrap();
        let receipt = toml::to_string(&serde_json::json!({
            "schema_version": 2,
            "entries": [{
                "category": "demo", "command": "tool", "mode": "snapshot",
                "source_path": installed.join(script),
                "rendered_path": state.join("rendered/shell/demo").join(script),
                "runtime": "native", "content_hash": shine_core::install::hash_content(current.as_bytes())
            }]
        })).unwrap();
        fs::write(state.join("shell-manifest.toml"), &receipt).unwrap();
        let config = fs::read(state.join("config.toml")).unwrap();
        for args in [
            vec!["info", "shell/demo/tool", "--diff"],
            vec!["update", "shell/demo/tool", "--diff"],
            vec!["update", "--diff"],
        ] {
            let output = fixture.run(&args);
            success(&output);
            assert!(output.stderr.is_empty(), "{output:?}");
            let text = stdout(&output);
            assert!(text.contains(fragment), "{args:?}: {text:?}");
            assert!(text.contains("update available"), "{text:?}");
            assert!(
                text.chars().all(|ch| !ch.is_control() || ch == '\n'),
                "{text:?}"
            );
            assert_eq!(
                fs::read(installed.join(script)).unwrap(),
                current.as_bytes()
            );
            assert_eq!(fs::read(preset.join(script)).unwrap(), expected.as_bytes());
            for path in [&preset, &installed] {
                assert_eq!(
                    fs::read_to_string(path.join("shine.toml")).unwrap(),
                    metadata
                );
            }
            assert_eq!(
                fs::read_to_string(state.join("shell-manifest.toml")).unwrap(),
                receipt
            );
            assert_eq!(fs::read(state.join("config.toml")).unwrap(), config);
            for absent in [
                "trust.toml",
                "app-manifest.toml",
                "rendered",
                "bin/tool",
                "bin/tool.cmd",
            ] {
                assert!(!state.join(absent).exists(), "unexpected {absent}");
            }
        }
    }
}

#[test]
fn app_info_diff_escapes_terminal_controls_without_mutating_content_or_state() {
    let fixture = Fixture::new();
    let destination_dir = fixture.0.join(if cfg!(unix) {
        "destination\nFORGED_HEADER"
    } else {
        "destination"
    });
    let preset = fixture.0.join("state/presets/app/demo");
    fs::create_dir_all(&preset).unwrap();
    let metadata = format!(
        "metadata_schema_version = 2\ndest = {:?}\n[[files]]\nsource = 'config.txt'\n",
        destination_dir.to_str().unwrap()
    );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    let source = preset.join("config.txt");
    let destination = destination_dir.join("config.txt");
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    let current = b"context\x07\nold\x1b[2J\t\nend\n";
    let expected = b"context\x07\nnew\x1b[H\rREPLACED\t\nend\n";
    fs::write(&source, expected).unwrap();
    fs::write(&destination, current).unwrap();
    let config = fs::read(fixture.0.join("state/config.toml")).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
    command
        .args(["app", "info", "demo", "--diff"])
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE");
    let output = fixture.run_command(command);
    success(&output);
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = stdout(&output);
    assert!(
        text.contains(&format!(
            "--- {}\n+++ expected: app/demo/config.txt\n@@ ",
            destination.display().to_string().replace('\n', "\\n")
        )),
        "{text:?}"
    );
    // Uninstalled App info previews the expected content against an empty file.
    for escaped in ["+context\\u{7}", "+new\\u{1b}[H", "\\r", "REPLACED\\t"] {
        assert!(text.contains(escaped), "missing {escaped:?} in {text:?}");
    }
    assert!(
        text.chars().all(|ch| !ch.is_control() || ch == '\n'),
        "raw control character in {text:?}"
    );
    assert_eq!(fs::read(&source).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(preset.join("shine.toml")).unwrap(),
        metadata
    );
    assert_eq!(fs::read(&destination).unwrap(), current);
    assert_eq!(
        fs::read(fixture.0.join("state/config.toml")).unwrap(),
        config
    );
    for state in ["app-manifest.toml", "trust.toml"] {
        assert!(!fixture.0.join("state").join(state).exists());
    }
}

#[cfg(unix)]
#[test]
fn shell_diff_missing_paths_escape_controls_without_repairing_state() {
    for (mode, notice) in [
        ("snapshot", "Managed snapshot is missing:"),
        ("live", "Current script is missing:"),
    ] {
        let mut fixture = Fixture::new();
        let root = fixture.0.with_extension("missing\nFORGED\u{1b}[2J");
        fs::rename(&fixture.0, &root).unwrap();
        fixture.0 = root;
        let state = fixture.0.join("state");
        let config = format!("schema_version=3\nexternal_shell_mode='{mode}'\n");
        fs::write(state.join("config.toml"), &config).unwrap();
        let preset = state.join("presets/shell/demo");
        fs::create_dir_all(&preset).unwrap();
        let metadata = "[[files]]\nsource='tool.sh'\ntarget='tool'\ntransforms=['template']\n";
        fs::write(preset.join("shine.toml"), metadata).unwrap();
        fs::write(preset.join("tool.sh"), "# never executed\n").unwrap();
        let receipt = toml::to_string(&serde_json::json!({
            "schema_version": 2,
            "entries": [{
                "category": "demo", "command": "tool", "mode": mode,
                "source_path": preset.join("tool.sh"),
                "rendered_path": state.join("rendered/shell/demo/tool.sh"),
                "runtime": "native", "transforms": ["template"], "content_hash": 0
            }]
        }))
        .unwrap();
        fs::write(state.join("shell-manifest.toml"), &receipt).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command
            .args(["info", "shell/demo/tool", "--diff"])
            .env_remove("FORCE_COLOR")
            .env_remove("CLICOLOR_FORCE");
        let output = fixture.run_command(command);
        success(&output);
        let text = stdout(&output);
        let line = text.lines().find(|line| line.starts_with(notice)).unwrap();
        assert!(line.contains("missing\\nFORGED\\u{1b}[2J"), "{text:?}");
        assert!(
            text.chars().all(|ch| !ch.is_control() || ch == '\n'),
            "{text:?}"
        );
        assert_eq!(
            fs::read_to_string(state.join("shell-manifest.toml")).unwrap(),
            receipt
        );
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).unwrap(),
            config
        );
        assert_eq!(
            fs::read_to_string(preset.join("shine.toml")).unwrap(),
            metadata
        );
        assert_eq!(
            fs::read_to_string(preset.join("tool.sh")).unwrap(),
            "# never executed\n"
        );
        for absent in ["trust.toml", "rendered", "installed", "bin/tool"] {
            assert!(!state.join(absent).exists(), "unexpected {absent}");
        }
    }
}

#[test]
fn shell_info_scopes_category_and_command_queries_to_the_requested_preset() {
    let fixture = Fixture::new();
    let demo = fixture.write_shell_tool("demo", "# Demo command\n");
    let wip = fixture.write_shell_tool("wip", "# Work in progress\n");
    fs::write(wip.join("shine.toml"), "[[files]]\nsource =").unwrap();

    for target in ["demo", "demo/tool"] {
        let output = fixture.run(&["shell", "info", target]);
        success(&output);
        assert!(stdout(&output).contains("Demo command"), "{output:?}");
    }
    fs::write(demo.join("shine.toml"), "[[files]]\nsource =").unwrap();
    let output = fixture.run(&["shell", "info", "demo"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("shell/demo/shine.toml"),
        "{output:?}"
    );
}

#[test]
fn qualified_info_scopes_available_installed_and_receipt_only_shell_queries() {
    let fixture = Fixture::new();
    let demo = fixture.write_shell_tool("demo", "# Demo command\n");
    let wip = fixture
        .write_shell_tool("wip", "# Work in progress\n")
        .join("shine.toml");
    let query = || fixture.run(&["info", "shell/demo/tool"]);
    let valid = fs::read(&wip).unwrap();
    fs::write(&wip, "[[files]]\nsource =").unwrap();
    let available = query();
    success(&available);
    assert!(
        stdout(&available).contains("[not installed]"),
        "{available:?}"
    );

    fs::write(&wip, valid).unwrap();
    success(&fixture.run(&["trust", "grant", "shell/demo/tool", "--yes"]));
    success(&fixture.run(&["shell", "install", "demo", "--yes"]));
    fs::write(&wip, "[[files]]\nsource =").unwrap();
    let installed = query();
    success(&installed);
    assert!(
        stdout(&installed).contains("Shell Preset: demo/tool"),
        "{installed:?}"
    );

    fs::write(demo.join("shine.toml"), "[[files]]\nsource =").unwrap();
    let invalid = query();
    assert_eq!(invalid.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("shell/demo/shine.toml"),
        "{invalid:?}"
    );

    fs::remove_dir_all(demo).unwrap();
    let missing = query();
    success(&missing);
    assert!(stdout(&missing).contains("preset missing"), "{missing:?}");
}

#[test]
fn qualified_info_prefers_an_installed_shell_alias_over_an_available_category() {
    let fixture = Fixture::new();
    fixture.write_shell_tool("shell", "# Installed alias\n");
    success(&fixture.run(&["trust", "grant", "shell/shell/tool", "--yes"]));
    success(&fixture.run(&["shell", "install", "shell", "--yes"]));
    let available = fixture.write_shell_tool("tool", "# Available category\n");
    fs::write(
        available.join("shine.toml"),
        format!(
            "[[files]]\nsource = '{}'\ntarget = 'other'\n",
            Fixture::TOOL_SCRIPT
        ),
    )
    .unwrap();
    let wip = fixture.write_shell_tool("wip", "# Under development\n");
    fs::write(wip.join("shine.toml"), "[[files]]\nsource =").unwrap();
    let output = fixture.run(&["info", "shell/tool"]);
    success(&output);
    assert!(
        stdout(&output).contains("Shell Preset: shell/tool"),
        "{output:?}"
    );
}

#[test]
fn shell_info_shows_command_status_and_only_relevant_details() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/shell/tools");
    fs::create_dir(&preset).unwrap();
    let script = if cfg!(windows) {
        "native.ps1"
    } else {
        "native.sh"
    };
    fs::write(
        preset.join("shine.toml"),
        format!(
            "description = 'Tools under test.'\n[[files]]\nsource = '{script}'\n\
             [[files]]\nsource = 'runner.ts'\nruntime = 'bun'\ntransforms = ['template']\n\
             env = [{{ source = 'QUALITY', target = 'IMAGE_QUALITY', sensitivity = 'plain' }}]\n"
        ),
    )
    .unwrap();
    fs::write(
        preset.join(script),
        "# Native summary.\n# Usage: native KEY\n",
    )
    .unwrap();
    fs::write(preset.join("runner.ts"), "// Bun summary.\n").unwrap();
    let bin = fixture.0.join("tools-bin");
    fs::create_dir(&bin).unwrap();
    let run = |target: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command.args(["shell", "info", target]).env("PATH", &bin);
        let output = fixture.run_command(command);
        success(&output);
        stdout(&output)
    };

    for (bun_available, runtime) in [
        (false, "bun (not found on PATH)"),
        (true, "bun (available)"),
    ] {
        if bun_available {
            fs::write(bin.join(if cfg!(windows) { "bun.exe" } else { "bun" }), "").unwrap();
        }
        let text = run("tools");
        let expected = format!(
            concat!(
                "tools  Tools under test.\n\n",
                "  ✗  native  [not installed]\n",
                "       Native summary.\n",
                "       Usage: native KEY\n\n",
                "  ✗  runner  [not installed]\n",
                "       Bun summary.\n",
                "       Runtime      {}\n",
                "       Transforms   template\n",
                "       Environment  QUALITY=IMAGE_QUALITY\n\n",
                "Run `shine install shell/tools` to install the tools category.\n",
            ),
            runtime
        );
        assert!(text.ends_with(&expected), "{text}");
    }

    for target in ["native", "tools/native"] {
        let text = run(target);
        let expected = format!(
            concat!(
                "tools  Tools under test.\n\n",
                "  ✗  native  [not installed]\n",
                "       Native summary.\n",
                "       Usage: native KEY\n",
                "       Source       shell/tools/{}\n\n",
                "Run `shine install shell/tools/native` to install this command.\n",
            ),
            script
        );
        assert!(text.ends_with(&expected), "{text}");
    }

    let launcher_dir = fixture.0.join("state/bin");
    fs::create_dir_all(&launcher_dir).unwrap();
    let launcher = launcher_dir.join(if cfg!(windows) {
        "native.ps1"
    } else {
        "native"
    });
    fs::write(&launcher, "foreign launcher\n").unwrap();
    let text = run("tools");
    assert!(
        text.contains("  !  native  [launcher ownership conflict]"),
        "{text}"
    );
    assert!(text.contains("  ✗  runner  [not installed]"), "{text}");
    assert!(
        text.ends_with("Run `shine info shell/tools --diff` to review the reported problems.\n"),
        "{text}"
    );
    assert!(!text.contains("Run `shine install"), "{text}");
    assert_eq!(fs::read_to_string(launcher).unwrap(), "foreign launcher\n");
}

#[test]
fn shell_info_hints_preserve_category_arguments_before_and_after_install() {
    for category in ["team tools", "it's", "-demo"] {
        let fixture = Fixture::new();
        let preset = fixture.write_shell_tool(category, "# never executed\n");
        let script = Fixture::TOOL_SCRIPT;
        let selector = format!("{category}/tool");
        let target = format!("shell/{selector}");
        let info = fixture.run(&["shell", "info", "--", category]);
        success(&info);
        let category_target = format!("shell/{category}");
        let text = stdout(&info);
        assert!(
            !text.contains(&format!("shell/{category}/{script}")),
            "{text}"
        );
        let suffix = format!("` to install the {category} category.");
        assert_hint_argv(
            hint(&text, "Run `", &suffix),
            &["shine", "install", &category_target],
        );

        success(&fixture.run(&["trust", "grant", &target, "--yes"]));
        success(&fixture.run(&["shell", "install", "--yes", "--", &selector]));
        let receipt = fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap();
        let text = fixture.run_stdout(&["shell", "info", "--", category]);
        assert!(
            text.ends_with("  ✓  tool  [up-to-date]\n       never executed\n"),
            "{text}"
        );

        fs::write(preset.join(script), "# Changed since installation\n").unwrap();
        let text = fixture.run_stdout(&["shell", "info", "--", category]);
        assert!(text.contains("  ↑  tool  [update available]\n"), "{text}");
        assert_hint_argv(
            hint(&text, "Run `", "` to apply available updates."),
            &["shine", "upgrade", &category_target],
        );
        assert_eq!(
            fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap(),
            receipt
        );
    }
}

#[test]
fn app_and_trust_hints_preserve_literal_category_arguments() {
    for category in ["demo", "demo space", "it's", "literal$HOME", "literal`tick"] {
        let fixture = Fixture::new();
        fixture.app(false);
        let preset = fixture.0.join("state/presets/app").join(category);
        if category != "demo" {
            fs::rename(fixture.0.join("state/presets/app/demo"), &preset).unwrap();
        }
        let metadata = fs::read_to_string(preset.join("shine.toml")).unwrap();
        fs::write(
            preset.join("shine.toml"),
            format!("{metadata}\n[artifact]\nscript = 'build.ts'\nteardown = 'build.ts'\n"),
        )
        .unwrap();
        fs::write(
            preset.join("build.ts"),
            format!(
                "await Bun.write({:?}, 'ran');\n",
                fixture.0.join("artifact-ran").to_str().unwrap()
            ),
        )
        .unwrap();
        let target = format!("app/{category}");
        let blocked = fixture.run(&["app", "artifact", "apply", category, "--yes"]);
        assert_eq!(blocked.status.code(), Some(1), "{blocked:?}");
        let error = String::from_utf8_lossy(&blocked.stderr);
        let inspect = error
            .split_once("run `")
            .unwrap()
            .1
            .split_once("` to review")
            .unwrap()
            .0;
        let grant = error
            .split_once("then `")
            .unwrap()
            .1
            .split_once("` if you accept")
            .unwrap()
            .0;
        assert_hint_argv(inspect, &["shine", "trust", "inspect", &target]);
        assert_hint_argv(grant, &["shine", "trust", "grant", &target]);
        let info = fixture.run(&["app", "info", category]);
        success(&info);
        assert_hint_argv(
            hint(&stdout(&info), "Run `", "` to install."),
            &["shine", "install", &target],
        );
        let text = fixture.run_stdout(&["trust", "inspect", &target]);
        let grant = text
            .lines()
            .find(|line| line.trim_start().starts_with("shine trust grant "))
            .unwrap()
            .trim();
        assert_hint_argv(grant, &["shine", "trust", "grant", &target]);
        let installed = fixture.run(&["app", "install", category, "--yes"]);
        success(&installed);
        assert_hint_argv(
            hint(&stdout(&installed), "managed files changed; run `", "`"),
            &["shine", "app", "artifact", "apply", category],
        );
        let info = fixture.run(&["app", "info", category]);
        success(&info);
        assert!(!stdout(&info).contains("--replace-managed"));
        fs::write(preset.join("config.txt"), "updated source\n").unwrap();
        let update = fixture.run(&["update"]);
        success(&update);
        assert_hint_argv(
            hint(&stdout(&update), "Run `", "` to apply updates."),
            &["shine", "upgrade", &target],
        );
        fs::write(fixture.0.join("destination/config.txt"), "user edit\n").unwrap();
        let text = fixture.run_stdout(&["app", "info", category]);
        assert!(
            text.contains("  ~  config.txt  [user modified]\n"),
            "{text}"
        );
        assert!(
            text.contains("  1 up to date · 1 user modified\n"),
            "{text}"
        );
        assert_hint_argv(
            hint(&text, "Run `", "` to replace user-modified managed files."),
            &["shine", "install", &target, "--replace-managed"],
        );
        let removed = fixture.run(&["app", "uninstall", category, "--yes"]);
        assert_eq!(removed.status.code(), Some(1), "{removed:?}");
        let text = stdout(&removed);
        assert_hint_argv(
            hint(&text, "Preview forced uninstall: ", ""),
            &[
                "shine",
                "app",
                "uninstall",
                "--force",
                "--dry-run",
                category,
            ],
        );
        assert!(
            text.contains("app_artifact_teardown_unverified"),
            "{removed:?}"
        );
        assert!(
            String::from_utf8_lossy(&removed.stderr).contains("Review external state manually"),
            "{removed:?}"
        );
        assert!(!text.contains("manual: shine app artifact remove"));
        assert_eq!(
            fs::read(fixture.0.join("destination/config.txt")).unwrap(),
            b"user edit\n"
        );
        assert!(!fixture.0.join("artifact-ran").exists());
    }
}

#[test]
fn stale_trust_list_hints_preserve_targets_without_changing_grants() {
    for category in ["demo", "demo space", "it's", "literal$HOME", "literal`tick"] {
        let fixture = Fixture::new();
        fixture.app(true);
        let preset = fixture.0.join("state/presets/app").join(category);
        if category != "demo" {
            fs::rename(fixture.0.join("state/presets/app/demo"), &preset).unwrap();
        }
        let target = format!("app/{category}");
        success(&fixture.run(&["trust", "grant", &target, "--yes"]));
        let store = fixture.0.join("state/trust.toml");
        let grants = fs::read(&store).unwrap();
        let current = fixture.run(&["trust", "list", "--verbose"]);
        success(&current);
        assert!(!stdout(&current).contains("Review"), "{current:?}");

        fs::write(preset.join("generate.ts"), "// changed; never executed\n").unwrap();
        for status in ["code changed", "capability missing"] {
            if status == "capability missing" {
                fs::remove_dir_all(&preset).unwrap();
            }
            let output = fixture.run(&["trust", "list", "--verbose"]);
            success(&output);
            assert!(output.stderr.is_empty(), "{output:?}");
            let text = stdout(&output);
            assert!(text.contains(status), "{text}");
            let review = text
                .lines()
                .find_map(|line| line.trim_start().strip_prefix("Review").map(str::trim))
                .unwrap();
            assert_hint_argv(review, &["shine", "trust", "inspect", &target]);
            assert_eq!(fs::read(&store).unwrap(), grants);
        }
        assert!(!fixture.0.join("generator-ran").exists());
    }
}

#[test]
fn update_aliases_report_the_resolved_installed_category_migration() {
    let f = Fixture::new();
    f.app(false);
    let manifest = f.0.join("state/presets/app/demo/shine.toml");
    let current = "metadata_schema_version = 2\ndest='~/.demo'\n[[files]]\nsource='config.txt'\ndisplay_name='User settings'\n[[files]]\nsource='manual.txt'\ndisplay_name='app/other'\n";
    fs::write(&manifest, current).unwrap();
    success(&f.run(&["app", "install", "demo", "--yes"]));
    let other = f.0.join("state/presets/app/other");
    fs::create_dir(&other).unwrap();
    fs::write(
        other.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/.other'\n[[files]]\nsource='canonical.txt'\n",
    )
    .unwrap();
    fs::write(other.join("canonical.txt"), b"other").unwrap();
    let info = f.run(&["info", "app/other", "--verbose"]);
    success(&info);
    assert!(stdout(&info).contains("manual.txt"), "{info:?}");
    for legacy in [true, false] {
        fs::write(
            &manifest,
            if legacy {
                current.replace("metadata_schema_version = 2\n", "")
            } else {
                current.to_owned()
            },
        )
        .unwrap();
        for target in [
            "app/demo/config.txt",
            "config.txt",
            "User settings",
            "demo/config.txt",
            "app/other",
        ] {
            let output = f.run(&["update", target]);
            assert_eq!(
                output.status.code(),
                Some(i32::from(legacy)),
                "{target}: {output:?}"
            );
            assert_eq!(
                stdout(&output).contains("migrate app/demo/shine.toml"),
                legacy,
                "{output:?}"
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stderr).contains("1 automatic change"),
                legacy,
                "{output:?}"
            );
        }
    }
    success(&f.run(&["app", "install", "other", "--yes"]));
    let canonical = f.run(&["info", "app/other", "--verbose"]);
    success(&canonical);
    assert!(
        stdout(&canonical).contains("canonical.txt"),
        "{canonical:?}"
    );
    assert!(!stdout(&canonical).contains("manual.txt"));
}

#[test]
fn installed_app_queries_skip_unused_templates_but_keep_installed_errors() {
    let f = Fixture::new();
    let unused = f.0.join("state/presets/app/unused");
    fs::create_dir(&unused).unwrap();
    fs::write(
        unused.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/unused'\n[[files]]\nsource='prefs'\ntransforms=['template']\n",
    ).unwrap();
    let template = unused.join("prefs");
    fs::write(&template, "@@UNSET@@").unwrap();
    for args in [
        &["update"][..],
        &["update", "--verbose", "--run-generators"],
    ] {
        let out = f.run(args);
        success(&out);
        assert!(!stdout(&out).contains("unused"), "{out:?}");
    }
    f.app(false);
    success(&f.run(&["app", "install", "demo", "--yes"]));
    fs::write(f.0.join("state/presets/app/demo/config.txt"), "changed\n").unwrap();
    for args in [
        &["update", "--diff"][..],
        &["update", "--verbose", "--diff"],
        &["update", "--run-generators", "--diff"],
        &["update", "config.txt"],
        &["info", "config.txt", "--diff"],
    ] {
        let out = f.run(args);
        success(&out);
        assert!(stdout(&out).contains("+changed"), "{args:?} {out:?}");
    }
    let assert_missing = |args: &[&str]| {
        let out = f.run(args);
        assert_eq!(out.status.code(), Some(1), "{args:?} {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("UNSET"),
            "{out:?}"
        );
    };
    assert_missing(&["app", "info", "unused"]);
    assert_missing(&["info", "app/unused"]);
    fs::write(&template, "before\n").unwrap();
    success(&f.run(&["app", "install", "unused", "--yes"]));
    fs::write(&template, "@@UNSET@@").unwrap();
    assert_missing(&["update"]);
    assert_missing(&["update", "--verbose", "--run-generators"]);
    assert_missing(&["info", "app/unused"]);
    success(&f.run(&["update", "app/demo"]));
}

#[test]
fn installed_app_queries_ignore_uninstalled_conflicts_and_their_generators() {
    let f = Fixture::new();
    f.app(false);
    success(&f.run(&["app", "install", "demo", "--yes"]));
    let apps = f.0.join("state/presets/app");
    f.app(true);
    fs::rename(apps.join("demo"), apps.join("unused")).unwrap();
    f.app(false);
    fs::write(apps.join("demo/config.txt"), "changed\n").unwrap();
    success(&f.run(&["trust", "grant", "app/unused", "--yes"]));
    let receipt = f.app_manifest_bytes();
    for args in [
        &["update", "--run-generators"][..],
        &["update", "--verbose", "--run-generators"],
        &["update", "--verbose"],
        &["update", "--diff"],
        &["update", "--verbose", "--diff"],
        &["info", "config.txt", "--verbose"],
        &["update", "config.txt"],
    ] {
        let text = f.run_stdout(args);
        assert!(text.contains("demo"), "{args:?} {text}");
        assert!(
            !text.contains("unused") && !text.contains("destination occupied"),
            "{args:?} {text}"
        );
        assert!(!f.0.join("generator-ran").exists(), "{args:?}");
    }
    assert_eq!(f.app_manifest_bytes(), receipt);
}

#[cfg(unix)]
#[test]
fn installed_app_queries_include_new_files_with_only_a_private_receipt() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new();
    f.0 = f.0.canonicalize().unwrap();
    f.app(false);
    let state = f.0.join("state");
    let path = state.join("app-secret-manifest.json");
    let store = serde_json::json!({"version": 2, "entries": [{
        "category": "demo", "source": "private.age", "target": f.0.join("private"),
        "source_version": "v1", "fingerprint": "fixture", "permissions": {"mode": 0o600}
    }]})
    .to_string();
    fs::write(&path, &store).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    for args in [
        &["update", "--diff"][..],
        &["update", "--verbose", "--diff", "--run-generators"],
        &["update", "config.txt"],
        &["info", "config.txt"],
    ] {
        let out = f.run(args);
        success(&out);
        assert!(stdout(&out).contains("demo/config.txt"), "{args:?} {out:?}");
    }
    assert_eq!(fs::read_to_string(path).unwrap(), store);
    assert!(!state.join("app-manifest.toml").exists());
    assert!(!state.join("app-secret-fingerprint.key").exists());
}

fn secret_update_fixture() -> (Fixture, impl Fn(bool)) {
    let mut f = Fixture::new();
    if cfg!(unix) {
        f.0 = f.0.canonicalize().unwrap();
    }
    let state = f.0.join("state");
    let preset = state.join("presets/app/demo");
    fs::create_dir(&preset).unwrap();
    fs::write(preset.join("shine.workspace.toml"),
        "version=3\n[env]\ndefault_mode='prod'\n[[file_groups.keys.files]]\nsource='key.enc'\ntarget='key'\n").unwrap();
    fs::write(preset.join("key.enc"), "not decryptable").unwrap();
    let configure = move |auto: bool| {
        fs::write(preset.join("shine.toml"), format!(
            "metadata_schema_version=3\ndest='~/service'\n[[secret_files]]\nworkspace='shine.workspace.toml'\nfile_group='keys'\nmode='prod'\nauto_decrypt={auto}\n"
        )).unwrap();
    };
    configure(false);
    success(&f.run(&["app", "install", "demo", "--yes"]));
    (f, configure)
}

#[test]
fn secret_update_checks_follow_auto_decrypt_without_releasing_files() {
    let (f, configure) = secret_update_fixture();
    let state = f.0.join("state");
    let target = f.0.join("home/service/key");
    let receipt = f.app_manifest_bytes();
    let check = |args: &[&str], expected: &str| {
        let out = f.run(args);
        success(&out);
        let text = stdout(&out);
        assert!(text.contains(expected), "{args:?} {text}");
        for wrong in [
            "partial install",
            "user-modified",
            "shine install app/demo",
            "private-marker",
        ] {
            assert!(
                !text.contains(wrong) && !String::from_utf8_lossy(&out.stderr).contains(wrong),
                "{args:?} {out:?}"
            );
        }
        assert_eq!(f.app_manifest_bytes(), receipt);
        for name in [
            "app-secret-manifest.json",
            "app-secret-operation.json",
            "app-secret-fingerprint.key",
        ] {
            assert!(!state.join(name).exists(), "{args:?} {name}");
        }
        text
    };
    check(&["update"], "Nothing to update");
    check(&["update", "--verbose"], "manual export");
    check(&["app", "info", "demo"], "manual export");
    assert!(!target.exists());
    configure(true);
    for (exists, expected) in [(false, "pending creation"), (true, "verification required")] {
        if exists {
            fs::write(&target, "private-marker").unwrap();
        }
        for args in [
            &["update"][..],
            &["update", "--verbose"],
            &["update", "--diff"],
            &["update", "--verbose", "--diff", "--run-generators"],
            &["update", "app/demo"],
            &["update", "app/demo/secret:key", "--diff"],
            &["info", "app/demo/secret:key", "--verbose", "--diff"],
            &["app", "info", "demo", "--diff"],
        ] {
            let text = check(args, expected);
            assert!(
                !text.contains("Nothing to update") && !text.contains("No update available"),
                "{text}"
            );
            if exists {
                if args[0] == "update" && args.contains(&"--verbose") {
                    assert!(text.contains("1 requiring verification"), "{text}");
                }
                assert!(
                    !text.contains("pending creation")
                        && text.contains("only if")
                        && !text.contains("update available")
                        && !text.contains("to apply updates"),
                    "{text}"
                );
                assert_eq!(fs::read(&target).unwrap(), b"private-marker");
            } else {
                assert!(!target.exists());
            }
        }
    }
    // A conditional adoption must not hide an independent update in the same category.
    fs::write(state.join("presets/app/demo/key.enc"), "rotated ciphertext").unwrap();
    let mixed = check(&["update", "--diff"], "verification required");
    assert!(
        mixed.contains("shine upgrade app/demo") && mixed.contains("key.enc"),
        "{mixed}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"private-marker");
}

#[cfg(unix)]
#[test]
fn secret_update_checks_preserve_managed_files_receipts_and_local_edits() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (f, configure) = secret_update_fixture();
    let state = f.0.join("state");
    let target = f.0.join("home/service/key");
    let private = state.join("app-secret-manifest.json");
    let key = state.join("app-secret-fingerprint.key");
    let original = b"private-marker";
    let fingerprint =
        shine_core::runtime::secret_files::keyed_fingerprint(&[7; 32], original).unwrap();
    fs::write(&target, original).unwrap();
    let meta = fs::metadata(&target).unwrap();
    let store = serde_json::json!({"version":2,"entries":[{
        "category":"demo", "source":"key.enc", "target":target, "source_version":"earlier",
        "fingerprint":fingerprint, "permissions":{"mode":0o600, "uid":meta.uid(), "gid":meta.gid()}
    }]})
    .to_string();
    fs::write(&private, &store).unwrap();
    fs::write(&key, [7; 32]).unwrap();
    for path in [&target, &key, &private] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let receipt = f.app_manifest_bytes();
    let check = |args: &[&str], expected: &str| {
        let before = fs::read(&target).ok();
        let out = f.run(args);
        success(&out);
        let text = stdout(&out);
        assert!(text.contains(expected), "{args:?} {text}");
        for marker in ["private-marker", &fingerprint] {
            assert!(
                !text.contains(marker) && !String::from_utf8_lossy(&out.stderr).contains(marker)
            );
        }
        assert_eq!(fs::read(&target).ok(), before);
        assert_eq!(fs::read(&key).unwrap(), [7; 32]);
        assert_eq!(fs::read_to_string(&private).unwrap(), store);
        assert_eq!(f.app_manifest_bytes(), receipt);
        assert!(!state.join("app-secret-operation.json").exists());
    };
    configure(true);
    check(&["update"], "shine upgrade app/demo");
    check(&["update", "--diff"], "managed secret update pending");
    check(&["update", "app/demo"], "managed secret update pending");
    check(
        &["info", "app/demo/secret:key", "--verbose", "--diff"],
        "redacted",
    );
    configure(false);
    check(&["update"], "Nothing to update");
    check(&["update", "app/demo"], "No update available");
    configure(true);
    fs::write(&target, "edited-private-marker").unwrap();
    check(&["update", "--diff"], "user modified");
    check(&["update", "app/demo"], "user modified");
    fs::remove_file(&target).unwrap();
    check(&["update", "--verbose"], "managed secret file missing");
    check(&["update", "app/demo"], "managed secret file missing");
    configure(false);
    check(&["app", "info", "demo"], "automatic decryption disabled");
    let out = f.run(&["app", "info", "demo"]);
    assert!(!stdout(&out).contains("shine install app/demo"), "{out:?}");
}

#[test]
fn installed_inventory_is_independent_of_unrelated_app_metadata() {
    let f = Fixture::new();
    f.app(false);
    success(&f.run(&["app", "install", "demo", "--yes"]));
    let receipt = f.app_manifest_bytes();
    let apps = f.0.join("state/presets/app");
    let invalid = "metadata_schema_version=900\ndest='~/.other'\n";
    fs::create_dir(apps.join("other")).unwrap();
    fs::write(apps.join("other/shine.toml"), invalid).unwrap();
    let inventory = f.run(&["list"]);
    success(&inventory);
    assert!(stdout(&inventory).contains("demo"));
    assert!(inventory.stderr.is_empty(), "{inventory:?}");
    fs::write(apps.join("demo/shine.toml"), invalid).unwrap();
    let failed = f.run(&["list"]);
    assert!(!failed.status.success(), "{failed:?}");
    assert!(stdout(&failed).contains("demo"));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("app/demo/shine.toml"));
    assert_eq!(f.app_manifest_bytes(), receipt);
}

#[test]
fn missing_sources_use_the_same_logical_key_as_the_install_receipt() {
    let f = Fixture::new();
    f.app(false);
    let app = f.0.join("state/presets/app/demo");
    fs::create_dir(app.join("sub")).unwrap();
    fs::rename(app.join("config.txt"), app.join("sub/config.txt")).unwrap();
    let path = app.join("shine.toml");
    let metadata = fs::read_to_string(&path)
        .unwrap()
        .replace("source = 'config.txt'", "source = 'sub//config.txt'");
    fs::write(&path, &metadata).unwrap();
    success(&f.run(&["app", "install", "demo", "--yes"]));
    let receipt_path = f.0.join("state/app-manifest.toml");
    let mut receipt: toml::Table =
        toml::from_str(&fs::read_to_string(&receipt_path).unwrap()).unwrap();
    for spelling in ["app/demo/sub//config.txt", "app/demo/sub/config.txt"] {
        let entry = receipt["entries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["source"].as_str().unwrap().ends_with("config.txt"))
            .unwrap();
        entry["source"] = spelling.into();
        let bytes = toml::to_string(&receipt).unwrap();
        fs::write(&receipt_path, &bytes).unwrap();
        let inventory = f.run(&["list"]);
        success(&inventory);
        assert!(
            !stdout(&inventory).contains("Preset source missing"),
            "{inventory:?}"
        );
        assert_eq!(f.app_manifest_bytes(), bytes.as_bytes());
    }
    let entries = receipt["entries"].as_array_mut().unwrap();
    let mut historical = entries
        .iter()
        .find(|e| e["source"].as_str().unwrap().ends_with("config.txt"))
        .unwrap()
        .clone();
    historical["source"] = "app/demo/sub/./config.txt".into();
    historical["destination"] = f.0.join("old").to_str().unwrap().into();
    entries.insert(0, historical);
    let receipt = toml::to_string(&receipt).unwrap().into_bytes();
    fs::write(&receipt_path, &receipt).unwrap();
    fs::write(
        path,
        metadata.replace("[[files]]\nsource = 'sub//config.txt'\n", ""),
    )
    .unwrap();
    let inventory = f.run(&["list"]);
    success(&inventory);
    assert!(
        stdout(&inventory).contains("sub/config.txt: Preset source missing")
            && stdout(&inventory)
                .matches("config.txt: Preset source missing")
                .count()
                == 1,
        "{inventory:?}"
    );
    assert_eq!(f.app_manifest_bytes(), receipt);
}

#[test]
fn missing_app_source_hints_preserve_arguments_and_installed_state() {
    let fixture = Fixture::new();
    fixture.app(false);
    let category = "missing space's";
    let preset = fixture.0.join("state/presets/app").join(category);
    fs::rename(fixture.0.join("state/presets/app/demo"), &preset).unwrap();
    success(&fixture.run(&["app", "install", category, "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    let metadata = fs::read_to_string(preset.join("shine.toml")).unwrap();
    fs::write(
        preset.join("shine.toml"),
        metadata.replace("[[files]]\nsource = 'config.txt'\n", ""),
    )
    .unwrap();
    let target = format!("app/{category}");
    for args in [
        vec!["update"],
        vec!["list"],
        vec!["update", "--verbose"],
        vec!["update", "--verbose", "--diff"],
        vec!["upgrade", &target, "--yes"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        let text = stdout(&output);
        assert!(text.contains("Preset source missing"), "{output:?}");
        assert_hint_argv(
            hint(&text, "Preview uninstall: ", ""),
            &["shine", "app", "uninstall", "--dry-run", category],
        );
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(
            fs::read(fixture.0.join("destination/config.txt")).unwrap(),
            b"static-v1\n"
        );
    }
}

#[test]
fn leading_hyphen_uninstall_hints_reach_the_cli_parser_without_changing_state() {
    use clap::Parser;
    let fixture = Fixture::new();
    fixture.app(false);
    let category = "-demo";
    let preset = fixture.0.join("state/presets/app").join(category);
    fs::rename(fixture.0.join("state/presets/app/demo"), &preset).unwrap();
    success(&fixture.run(&["app", "install", "--yes", "--", category]));
    let metadata = fs::read_to_string(preset.join("shine.toml")).unwrap();
    fs::write(
        preset.join("shine.toml"),
        metadata.replace("[[files]]\nsource = 'config.txt'\n", ""),
    )
    .unwrap();
    let receipt = fixture.app_manifest_bytes();
    for args in [
        vec!["list"],
        vec!["update"],
        vec!["upgrade", "app/-demo", "--yes"],
    ] {
        let text = fixture.run_stdout(&args);
        let command = hint(&text, "Preview uninstall: ", "");
        let argv: Vec<_> = command.split_whitespace().collect();
        cli::commands::Cli::try_parse_from(&argv).unwrap();
        success(&fixture.run(&argv[1..]));
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(
            fs::read(fixture.0.join("destination/config.txt")).unwrap(),
            b"static-v1\n"
        );
        assert_eq!(
            fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
            b"manual-v1\n"
        );
    }
}

#[test]
fn missing_shell_hints_preserve_special_names_and_dry_run_state() {
    for (category, posix, powershell) in [
        (
            "missing space",
            "'missing space/tool'",
            "'missing space/tool'",
        ),
        ("it's", "'it'\\''s/tool'", "'it''s/tool'"),
        ("-demo", "-- -demo/tool", "-- -demo/tool"),
    ] {
        let fixture = Fixture::new();
        fs::write(
            fixture.0.join("state/config.toml"),
            "schema_version = 3\nexternal_shell_mode = 'snapshot'\n",
        )
        .unwrap();
        let preset = fixture.write_shell_tool(category, "# never executed\n");
        let script = Fixture::TOOL_SCRIPT;
        let selector = format!("{category}/tool");
        let target = format!("shell/{selector}");
        success(&fixture.run(&["trust", "grant", &target, "--yes"]));
        success(&fixture.run(&["shell", "install", "--yes", "--", &selector]));
        fs::remove_dir_all(&preset).unwrap();

        let mut paths = vec![
            fixture.0.join("state/shell-manifest.toml"),
            fixture.0.join("state/config.toml"),
            fixture.0.join("state/trust.toml"),
            fixture
                .0
                .join("state/installed/shell")
                .join(category)
                .join(script),
        ];
        let launchers = if cfg!(windows) {
            &["tool.ps1", "tool.cmd"][..]
        } else {
            &["tool"][..]
        };
        for launcher in launchers {
            paths.push(fixture.0.join("state/bin").join(launcher));
        }
        let read_state = || {
            paths
                .iter()
                .map(|path| (fs::read(path).unwrap(), fs::read_link(path).ok()))
                .collect::<Vec<_>>()
        };
        let before = read_state();
        let category_target = format!("shell/{category}");
        for args in [
            vec!["update"],
            vec!["update", "--verbose"],
            vec!["update", &category_target],
            vec!["update", &target],
        ] {
            let output = fixture.run(&args);
            success(&output);
            assert_eq!(read_state(), before, "{category}: {args:?}");
            let text = stdout(&output);
            let operands = text
                .split_once("`shine shell uninstall ")
                .unwrap_or_else(|| panic!("missing uninstall hint in {text}"))
                .1
                .split('`')
                .next()
                .unwrap();
            assert_eq!(operands, if cfg!(windows) { powershell } else { posix });
            let preview = format!("shine shell uninstall --dry-run {operands}");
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
                // An alias invokes the native CLI; a PowerShell function would consume `--`.
                command.args(["-NoProfile", "-NonInteractive", "-Command"]);
                command.arg(format!(
                    "Set-Alias shine {}; {preview}; exit $LASTEXITCODE",
                    shine_core::shell_quote::powershell_single_quote(env!("CARGO_BIN_EXE_shine"))
                ));
                command
            };
            let preview = fixture.run_command(shell);
            success(&preview);
            let text = stdout(&preview);
            assert!(
                text.contains("[dry-run] No files will be modified."),
                "{text}"
            );
            assert!(
                text.lines().any(|line| line.starts_with("Bin Links")
                    && line
                        .trim_end()
                        .ends_with(&format!("{} would remove", launchers.len()))),
                "{text}"
            );
            assert_eq!(read_state(), before, "{category}: {args:?}");
            assert!(!preset.exists());
        }
    }
}

#[test]
fn shell_trust_remediation_preserves_target_and_required_mode_without_enrolling() {
    for live in [false, true] {
        let fixture = Fixture::new();
        let config = format!(
            "schema_version = 3\nexternal_shell_mode = '{}'\n",
            if live { "live" } else { "snapshot" }
        );
        fs::write(fixture.0.join("state/config.toml"), &config).unwrap();
        let category = "demo space's";
        fixture.write_shell_tool(category, "# not executed\n");
        let selector = format!("{category}/tool");
        let target = format!("shell/{selector}");
        let output = fixture.run(&["shell", "install", &selector, "--yes"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let text = stdout(&output);
        assert!(
            text.contains(if live {
                "shell_live_requires_development_trust"
            } else {
                "shell_external_code_not_allowed"
            }),
            "{output:?}"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        let inspect = error
            .split_once("run `")
            .unwrap()
            .1
            .split_once("` to review")
            .unwrap()
            .0;
        assert_hint_argv(inspect, &["shine", "trust", "inspect", &target]);
        let grant = error
            .split_once(if live { "source, run `" } else { "then `" })
            .unwrap()
            .1
            .split('`')
            .next()
            .unwrap();
        let mut expected = vec!["shine", "trust", "grant", &target];
        if live {
            expected.push("--development");
            assert!(error.contains("long-term authorization of future code"));
            assert!(error.contains("external_shell_mode = \"snapshot\""));
        } else {
            assert!(!error.contains("--development"));
        }
        assert_hint_argv(grant, &expected);
        assert_eq!(
            fs::read_to_string(fixture.0.join("state/config.toml")).unwrap(),
            config
        );
        assert!(!fixture.0.join("state/trust.toml").exists());
        assert!(!fixture.0.join("state/shell-manifest.toml").exists());
        assert!(!fixture.0.join("state/bin/tool").exists());
    }
}

#[test]
fn status_keeps_receipt_only_apps_visible_and_preserves_the_true_empty_state() {
    let fixture = Fixture::new();
    fixture.app(false);
    for args in [
        vec!["update", "--verbose"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        assert!(
            stdout(&output).contains("shine list --available")
                && !stdout(&output).contains("shine app install"),
            "{output:?}"
        );
        assert!(!stdout(&output).contains("Preset source missing"));
        assert!(!fixture.0.join("state/app-manifest.toml").exists());
    }

    let category = "missing space's";
    let preset = fixture.0.join("state/presets/app").join(category);
    fs::rename(fixture.0.join("state/presets/app/demo"), &preset).unwrap();
    success(&fixture.run(&["app", "install", category, "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    let config = fs::read(fixture.0.join("state/config.toml")).unwrap();
    fs::write(fixture.0.join("destination/config.txt"), "user edit\n").unwrap();
    fs::remove_dir_all(&preset).unwrap();
    for args in [
        vec!["list"],
        vec!["update"],
        vec!["update", "--diff"],
        vec!["update", "--verbose"],
        vec!["update", "--verbose", "--diff"],
        vec!["update", "--verbose", "--run-generators"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        let text = stdout(&output);
        assert!(!text.contains("Nothing installed yet"), "{output:?}");
        assert_eq!(
            text.matches("Preset source missing").count(),
            2,
            "{output:?}"
        );
        for resource in ["config.txt", "manual.txt"] {
            assert!(text.contains(&format!("app/{category} · {resource}: Preset source missing; installed content and receipt retained.")), "{output:?}");
        }
        assert_hint_argv(
            hint(&text, "Preview uninstall: ", ""),
            &["shine", "app", "uninstall", "--dry-run", category],
        );
        assert!(!text.contains("Run `shine upgrade"), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(
            fs::read(fixture.0.join("state/config.toml")).unwrap(),
            config
        );
        assert_eq!(
            fs::read(fixture.0.join("destination/config.txt")).unwrap(),
            b"user edit\n"
        );
        assert_eq!(
            fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
            b"manual-v1\n"
        );
        assert!(!preset.exists());
        assert!(!fixture.0.join("generator-ran").exists());
    }
}

#[tokio::test]
async fn sys_all_catalog_limits_guidance_to_current_os_without_changing_lookup() {
    let fixture = Fixture::new();
    let os = cli::sys::detect_os_id().await.unwrap();
    let foreign = if os == "ubuntu" { "macos" } else { "ubuntu" };
    for (os_id, unique, label) in [
        (os.as_str(), "local-only", "Local"),
        (foreign, "foreign-only", "Foreign"),
    ] {
        let preset = fixture.0.join("state/presets/sys").join(os_id);
        fs::create_dir_all(&preset).unwrap();
        let mut metadata = "version = 2\n".to_string();
        for id in ["shared", unique] {
            fs::write(preset.join(format!("{id}.txt")), "source\n").unwrap();
            metadata.push_str(&format!("[[items]]\nid = {id:?}\nlabel = '{label} {id}'\nmode = 'managed'\ndriver = 'split-dns'\nrequires_admin = true\nrequired_env = ['DOMAIN', 'SERVERS']\n[items.config]\ndomain_env = 'DOMAIN'\nservers_env = 'SERVERS'\n"));
        }
        fs::write(preset.join("shine.toml"), metadata).unwrap();
    }
    fs::write(
        fixture.0.join("state/shine.env.toml"),
        "DOMAIN='corp.test'\nSERVERS='10.0.0.1'\n",
    )
    .unwrap();
    let config = fs::read(fixture.0.join("state/config.toml")).unwrap();
    let all = fixture.run(&["sys", "list", "--all"]);
    success(&all);
    let text = stdout(&all);
    assert!(text.contains(&format!("{os} (current)")), "{text}");
    assert!(
        text.contains(&format!("{foreign} (catalog only)")),
        "{text}"
    );
    assert!(text.contains("Commands use the current OS"), "{text}");
    assert_eq!(
        text.matches("Run: shine sys enable shared").count(),
        1,
        "{text}"
    );
    assert!(text.contains("Run: shine sys enable local-only"), "{text}");
    assert!(
        !text.contains("Run: shine sys enable foreign-only"),
        "{text}"
    );
    let local = fixture.run(&["sys", "list"]);
    success(&local);
    assert!(!stdout(&local).contains("(current)"));
    assert!(!stdout(&local).contains("Foreign"));
    assert!(!stdout(&local).contains("catalog only"));
    for output in [&local, &all] {
        let text = stdout(output);
        let row = text
            .lines()
            .find(|line| line.contains("Local shared"))
            .unwrap();
        assert!(row.ends_with("Local shared"), "{row}");
    }
    let info = fixture.run(&["sys", "info", "shared"]);
    success(&info);
    assert!(stdout(&info).contains("Local shared"));
    let info = fixture.run(&["sys", "info", "foreign-only"]);
    assert_eq!(info.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&info.stderr).contains("unknown sys item"));
    let apply = fixture.run(&["sys", "enable", "shared", "--dry-run"]);
    success(&apply);
    assert!(stdout(&apply).contains("Local shared"), "{apply:?}");
    let apply = fixture.run(&["sys", "enable", "foreign-only", "--dry-run"]);
    assert_eq!(apply.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&apply.stderr).contains("unknown sys item"));
    for os_id in [os.as_str(), foreign] {
        assert!(!fixture.0.join(format!("{os_id}-shared.txt")).exists());
    }
    assert_eq!(
        fs::read(fixture.0.join("state/config.toml")).unwrap(),
        config
    );
    assert!(!fixture.0.join("state/sys-manifest.toml").exists());
}

#[test]
fn refresh_summary_distinguishes_preservation_failure_and_partial_progress() {
    for mixed in [false, true] {
        let fixture = Fixture::new();
        let preset = fixture.0.join("state/presets/app/demo");
        fs::create_dir_all(&preset).unwrap();
        let mut metadata = format!(
            "metadata_schema_version = 2\ndest = {:?}\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\nenvironment = [{{ name = 'ENABLE', sensitivity = 'plain' }}]\n",
            fixture.0.join("destination").to_str().unwrap()
        );
        for id in 0..if mixed { 3 } else { 1 } {
            metadata.push_str(&format!("[[files]]\nsource = '{id}.txt'\ngenerator = {{ script = '{id}.ts', runtime = 'bun', when_env = 'ENABLE', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], auto = false }}\n"));
            fs::write(preset.join(format!("{id}.txt")), "fallback\n").unwrap();
            fs::write(preset.join(format!("{id}.ts")), "console.log('v1');\n").unwrap();
        }
        fs::write(preset.join("shine.toml"), metadata).unwrap();
        success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        success(&fixture.run(&["app", "install", "demo", "--yes"]));
        let receipt = fixture.app_manifest_bytes();
        fs::write(fixture.0.join("destination/0.txt"), "user edit\n").unwrap();
        if mixed {
            fs::write(preset.join("1.ts"), "throw new Error('fixture failure');\n").unwrap();
            fs::write(preset.join("2.ts"), "console.log('v2');\n").unwrap();
            success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        }
        let denied = fixture.run(&["app", "refresh", "demo"]);
        assert_eq!(denied.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&denied.stderr).contains("approval requires"));
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        let output = fixture.run(&["app", "refresh", "demo", "--yes"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let text = stdout(&output);
        let summary = text
            .lines()
            .find(|line| line.contains("Refresh incomplete:"))
            .unwrap();
        assert!(summary.contains("user-modified (kept)"), "{output:?}");
        assert_eq!(
            fs::read(fixture.0.join("destination/0.txt")).unwrap(),
            b"user edit\n"
        );
        if mixed {
            assert!(
                summary.contains("1 updated, 1 user-modified (kept), 1 failed"),
                "{output:?}"
            );
            assert_eq!(
                fs::read(fixture.0.join("destination/1.txt")).unwrap(),
                b"v1\n"
            );
            assert_eq!(
                fs::read(fixture.0.join("destination/2.txt")).unwrap(),
                b"v2\n"
            );
            let before: shine_core::install::manifest::AppManifest =
                toml::from_slice(&receipt).unwrap();
            let after: shine_core::install::manifest::AppManifest =
                toml::from_slice(&fixture.app_manifest_bytes()).unwrap();
            for file in ["0.txt", "1.txt"] {
                let destination = fixture.0.join("destination").join(file);
                assert_eq!(
                    before
                        .entries
                        .iter()
                        .find(|entry| entry.destination == destination),
                    after
                        .entries
                        .iter()
                        .find(|entry| entry.destination == destination)
                );
            }
        } else {
            assert!(!summary.contains("failed"), "{output:?}");
            assert!(!String::from_utf8_lossy(&output.stderr).contains("failed to refresh"));
            assert_eq!(fixture.app_manifest_bytes(), receipt);
            success(&fixture.run(&["app", "refresh", "demo", "--force", "--yes"]));
            assert_eq!(
                fs::read(fixture.0.join("destination/0.txt")).unwrap(),
                b"v1\n"
            );
        }
    }
}

#[test]
fn manual_install_hint_protects_existing_generated_siblings_even_for_a_file_target() {
    let fixture = Fixture::installed_app_with_generator();
    let preset = fixture.0.join("state/presets/app/demo");
    let meta = preset.join("shine.toml");
    let original = fs::read_to_string(&meta).unwrap();
    let (_, generator) = original.split_once("generator = ").unwrap();
    let metadata = format!(
        "{}[[files]]\nsource = 'added.txt'\ngenerator = {generator}",
        original.replace("ENABLE", "OLD_TRIGGER")
    );
    fs::write(&meta, &metadata).unwrap();
    fs::write(preset.join("manual.txt"), "static placeholder").unwrap();
    fs::write(preset.join("added.txt"), "new placeholder").unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    for args in [
        &["update", "--run-generators"][..],
        &["update", "app/demo/added.txt", "--run-generators"],
        &["info", "app/demo/added.txt", "--run-generators"],
        &["app", "info", "demo", "--run-generators"],
    ] {
        let text = fixture.run_stdout(args);
        assert!(
            text.contains("OLD_TRIGGER")
                && text.contains("manual.txt")
                && text.contains("static fallback"),
            "{args:?}: {text}"
        );
        assert!(
            !text.contains("shine app install") && !text.contains("shine install app/demo"),
            "{text}"
        );
    }
    fixture.assert_manual_app_unchanged(&receipt, &metadata);
    assert!(!fixture.0.join("destination/added.txt").exists());
}

#[test]
fn missing_auto_trigger_preserves_installed_output_in_checks_and_upgrade() {
    let f = Fixture::installed_app_with_generator();
    let meta = f.0.join("state/presets/app/demo/shine.toml");
    let metadata = fs::read_to_string(&meta)
        .unwrap()
        .replace("auto = false", "auto = true");
    fs::write(&meta, &metadata).unwrap();
    fs::write(meta.with_file_name("manual.txt"), "unused fallback").unwrap();
    fs::write(f.0.join("state/config.toml"), "schema_version = 3").unwrap();
    success(&f.run(&["trust", "grant", "app/demo", "--yes"]));
    let receipt = f.app_manifest_bytes();
    for args in [
        &["update", "app/demo", "--run-generators"][..],
        &["app", "info", "demo", "--run-generators"],
    ] {
        let text = f.run_stdout(args);
        assert!(
            text.contains("missing trigger input") && text.contains("ENABLE"),
            "{text}"
        );
        assert!(
            !text.contains("unused fallback") && !text.contains("update available"),
            "{text}"
        );
    }
    success(&f.run(&["upgrade", "app/demo", "--yes"]));
    f.assert_manual_app_unchanged(&receipt, &metadata);
    assert!(!f.0.join("generator-ran").exists());
}

#[test]
fn manual_blank_trigger_never_runs_or_promises_refresh() {
    let fixture = Fixture::installed_app_with_generator();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    for value in ["", "   "] {
        fs::write(
            fixture.0.join("state/config.toml"),
            format!("schema_version = 3\n[env]\nENABLE = '{value}'\n"),
        )
        .unwrap();
        let text = fixture.run_stdout(&["update", "app/demo/manual.txt", "--run-generators"]);
        assert!(
            text.contains("missing trigger input") && text.contains("ENABLE"),
            "{text}"
        );
        assert!(
            !text.contains("shine app refresh") && !text.contains("No update available"),
            "{text}"
        );
        assert!(!fixture.0.join("generator-ran").exists());
        assert_eq!(fixture.app_manifest_bytes(), receipt);
    }
}

#[test]
fn manual_json_inspection_distinguishes_occupied_keys_and_receipt_only_moves() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/app/demo");
    fs::create_dir_all(&preset).unwrap();
    let meta = preset.join("shine.toml");
    let header = "metadata_schema_version = 2\ndest = '~/demo'\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'data'\ninstall_mode = 'json-merge'\n";
    let generator = "generator = { script = 'gen.ts', runtime = 'bun', when_env = 'ENABLE', env = [{ source = 'ENABLE', sensitivity = 'plain' }], auto = false }\n";
    fs::write(&meta, format!("{header}managed_keys = ['a']\n")).unwrap();
    fs::write(preset.join("data"), r#"{"a":1,"b":2}"#).unwrap();
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let dest = fixture.0.join("home/demo/data");
    fs::write(&dest, r#"{"a":1,"b":9}"#).unwrap();
    fs::write(preset.join("gen.ts"), r#"console.log('{"a":2,"b":2}');"#).unwrap();
    fs::write(
        &meta,
        format!("{header}managed_keys = ['a','b']\n{generator}"),
    )
    .unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    for args in [
        &["update", "--run-generators"][..],
        &["update", "app/demo", "--run-generators"],
        &["info", "app/demo", "--run-generators"],
        &["app", "info", "demo", "--run-generators"],
    ] {
        let text = fixture.run_stdout(args);
        assert!(
            text.contains("Review ownership") && !text.contains("shine app refresh"),
            "{text}"
        );
    }
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    assert_eq!(fs::read_to_string(&dest).unwrap(), r#"{"a":1,"b":9}"#);

    // Retiring a leaves only b as a saved personal choice.
    let personal = format!("{header}managed_keys = ['b']\n");
    fs::write(&meta, &personal).unwrap();
    success(&fixture.run(&["upgrade", "app/demo", "--yes"]));
    fs::write(fixture.0.join("state/config.toml"), "schema_version = 3\n").unwrap();
    let receipt = fixture.app_manifest_bytes();
    let before = fs::read(&dest).unwrap();
    for moved in [false, true] {
        let target = if moved { "target = 'moved'\n" } else { "" };
        fs::write(&meta, format!("{personal}{target}{generator}")).unwrap();
        let text = fixture.run_stdout(&["update", "--verbose", "--diff", "--run-generators"]);
        assert!(
            !text.contains("missing trigger")
                && !text.contains("shine app refresh")
                && !text.contains("Unable to render"),
            "{text}"
        );
        assert_eq!(text.contains("shine upgrade app/demo"), moved, "{text}");
        assert_eq!(text.contains("moves only the receipt"), moved, "{text}");
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(fs::read(&dest).unwrap(), before);
        assert!(!fixture.0.join("home/demo/moved").exists());
    }
}

#[test]
fn manual_inspection_distinguishes_new_moved_and_untriggered_files() {
    for kind in ["new", "moved", "untriggered"] {
        let fixture = Fixture::installed_app_with_generator();
        let preset = fixture.0.join("state/presets/app/demo");
        let meta = preset.join("shine.toml");
        let original = fs::read_to_string(&meta).unwrap();
        let metadata = match kind {
            "new" => {
                fs::write(preset.join("added.txt"), "placeholder").unwrap();
                original.replace(
                    "source = 'manual.txt'",
                    "source = 'manual.txt'\n[[files]]\nsource = 'added.txt'",
                )
            }
            "moved" => original.replace(
                "source = 'manual.txt'",
                "source = 'manual.txt'\ntarget = 'moved.txt'",
            ),
            _ => {
                fs::write(preset.join("manual.txt"), "placeholder").unwrap();
                original.replace("ENABLE", "SURGE_SUBSCRIPTION_URL")
            }
        };
        fs::write(meta, &metadata).unwrap();
        success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        let receipt = fixture.app_manifest_bytes();
        let target = if kind == "new" {
            "app/demo/added.txt"
        } else {
            "app/demo/manual.txt"
        };
        for args in [
            &["update"][..],
            &["update", "--diff"],
            &["update", "--verbose"],
            &["update", "--verbose", "--diff"],
            &["update", "app/demo"],
            &["update", target, "--verbose"],
            &["info", target, "--diff"],
            &["info", target, "--verbose"],
            &["app", "info", "demo", "--diff"],
        ] {
            let mut args = args.to_vec();
            args.push("--run-generators");
            let text = fixture.run_stdout(&args);
            assert!(
                !text.contains("shine app refresh")
                    && !text.contains("shine upgrade app/demo")
                    && !text.contains("Run `shine upgrade`")
                    && !text.contains("Nothing to update")
                    && !text.contains("No update available"),
                "{args:?}: {text}"
            );
            match kind {
                "new" => assert!(
                    text.contains("shine app install demo") && text.contains("added.txt"),
                    "{args:?}: {text}"
                ),
                "moved" => assert!(
                    text.contains("destination changed")
                        && text.contains("destination/manual.txt")
                        && text.contains("destination/moved.txt")
                        && !text.contains("shine app install")
                        && !text.contains("shine install"),
                    "{args:?}: {text}"
                ),
                _ => assert!(
                    text.contains("generator not evaluated")
                        && text.contains("SURGE_SUBSCRIPTION_URL")
                        && !text.contains("placeholder")
                        && !text.contains("update available"),
                    "{args:?}: {text}"
                ),
            }
        }
        fixture.assert_manual_app_unchanged(&receipt, &metadata);
        assert_eq!(
            fixture.0.join("generator-ran").exists(),
            kind != "untriggered"
        );
        assert!(!fixture.0.join("destination/added.txt").exists());
        assert!(!fixture.0.join("destination/moved.txt").exists());
    }
}

#[test]
fn manual_inspection_keeps_fallback_refresh_and_static_update_beside_unavailable_files() {
    let fixture = Fixture::new();
    fixture.app(false);
    let preset = fixture.0.join("state/presets/app/demo");
    let meta = preset.join("shine.toml");
    let mut installed = fs::read_to_string(&meta).unwrap();
    for name in ["disabled.txt", "old.txt"] {
        installed.push_str(&format!("[[files]]\nsource = '{name}'\n"));
        fs::write(preset.join(name), "installed\n").unwrap();
    }
    fs::write(&meta, installed).unwrap();
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    fixture.app(true);
    fs::write(preset.join("config.txt"), "static-v2\n").unwrap();
    fs::write(
        preset.join("primary.ts"),
        "throw new Error('unexpected primary');\n",
    )
    .unwrap();
    let metadata = fs::read_to_string(&meta)
        .unwrap()
        .replace("list_mode = 'files'", "list_mode = 'category'");
    let (prefix, fallback) = metadata.split_once("generator = ").unwrap();
    let primary = "{ script = 'primary.ts', runtime = 'bun', when_env = 'URL_KEY', env = [{ source = 'URL_KEY', sensitivity = 'secret' }], auto = false";
    fs::write(preset.join("added.txt"), "placeholder").unwrap();
    let metadata = format!(
        "{prefix}generator = {primary}, fallback = {} }}\n[[files]]\nsource = 'disabled.txt'\ngenerator = {primary} }}\n[[files]]\nsource = 'old.txt'\ntarget = 'new.txt'\ngenerator = {fallback}[[files]]\nsource = 'added.txt'\ngenerator = {fallback}",
        fallback.trim()
    );
    fs::write(&meta, &metadata).unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    for args in [
        &["update"][..],
        &["update", "--diff"],
        &["update", "--verbose"],
        &["update", "--verbose", "--diff"],
        &["update", "app/demo"],
        &["info", "app/demo"],
        &["app", "info", "demo"],
    ] {
        let mut args = args.to_vec();
        args.push("--run-generators");
        let text = fixture.run_stdout(&args);
        assert!(
            text.contains("shine app refresh demo manual.txt")
                && !text.contains("shine app install demo")
                && !text.contains("shine app refresh demo added.txt")
                && text.contains("before installation")
                && !text.contains("shine app refresh demo old.txt")
                && !text.contains("shine app refresh demo disabled.txt")
                && text.contains("URL_KEY")
                && text.contains("destination changed"),
            "{args:?}: {text}"
        );
        if args[0] == "update" && !args.contains(&"app/demo") {
            assert!(text.contains("shine upgrade app/demo"), "{args:?}: {text}");
            if args.contains(&"--verbose") {
                assert!(
                    text.contains("1 update available") && text.contains("1 refresh available"),
                    "{args:?}: {text}"
                );
            }
        }
        if args.contains(&"--diff") || args[0] == "update" && args.contains(&"app/demo") {
            assert!(
                text.contains("+static-v2") && text.contains("+manual-v2"),
                "{args:?}: {text}"
            );
        }
    }
    fixture.assert_manual_app_unchanged(&receipt, &metadata);
    for name in ["disabled.txt", "old.txt"] {
        assert_eq!(
            fs::read(fixture.0.join("destination").join(name)).unwrap(),
            b"installed\n"
        );
    }
    assert!(!fixture.0.join("destination/new.txt").exists());
    assert!(!fixture.0.join("destination/added.txt").exists());
    assert_eq!(
        fs::read(fixture.0.join("destination/config.txt")).unwrap(),
        b"static-v1\n"
    );
}

#[test]
fn list_views_keep_deferred_generators_separate_from_upgrade_and_preserve_receipts() {
    let fixture = Fixture::installed_app_with_generator();
    fs::write(
        fixture.0.join("state/presets/app/demo/config.txt"),
        "static-v2\n",
    )
    .unwrap();
    let receipt = fixture.app_manifest_bytes();
    for args in [
        vec!["list"],
        vec!["update"],
        vec!["update", "--diff"],
        vec!["update", "--verbose"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        let text = stdout(&output);
        assert!(text.contains("App Configs"), "{output:?}");
        if args[0] == "update" {
            assert!(
                text.contains(if args.len() == 1 {
                    "Skipped 1 generated file in app/demo."
                } else {
                    "not evaluated"
                }),
                "{output:?}"
            );
            assert!(!text.contains("shine app refresh"), "{output:?}");
        }
        assert!(!fixture.0.join("generator-ran").exists());
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(
            fs::read(fixture.0.join("destination/config.txt")).unwrap(),
            b"static-v1\n"
        );
        assert_eq!(
            fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
            b"manual-v1\n"
        );
    }
    // Explicit evaluation still checks scoped trust and renders failures before returning nonzero.
    for args in [
        vec!["update", "--run-generators"],
        vec!["update", "--verbose", "--run-generators"],
    ] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            if args.contains(&"--verbose") {
                stdout(&output).contains("generator trust required")
            } else {
                String::from_utf8_lossy(&output.stderr).contains(
                    "app/demo uses an external preset source and requires generator trust",
                )
            },
            "{output:?}"
        );
        assert!(!fixture.0.join("generator-ran").exists());
    }
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    for args in [
        vec!["update", "--run-generators"],
        vec!["update", "--diff", "--run-generators"],
        vec!["update", "--verbose", "--run-generators"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        let text = stdout(&output);
        assert!(
            text.contains("shine app refresh demo manual.txt"),
            "{output:?}"
        );
        assert!(text.contains("shine upgrade app/demo"), "{output:?}");
        assert!(fixture.0.join("generator-ran").exists());
        assert_eq!(fixture.app_manifest_bytes(), receipt);
        assert_eq!(
            fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
            b"manual-v1\n"
        );
    }
}

#[test]
fn status_prints_shell_attention_before_later_app_error_and_update_waits_for_queries() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/shell/demo");
    fs::create_dir_all(&preset).unwrap();
    fs::write(preset.join("shine.toml"), "[[files]]\nsource = 'run.ts'\ntarget = 'run'\nruntime = 'bun'\n[files.permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n").unwrap();
    fs::write(preset.join("run.ts"), "console.log('never executed');\n").unwrap();
    success(&fixture.run(&["trust", "grant", "shell/demo/run", "--yes"]));
    success(&fixture.run(&["shell", "install", "demo/run", "--yes"]));
    let bin = fixture.0.join("state/bin");
    let launcher = if cfg!(unix) {
        bin.join("run")
    } else {
        bin.join("run.ps1")
    };
    fs::write(&launcher, b"foreign replacement").unwrap();
    let receipt = fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap();
    let broken = fixture.0.join("state/presets/app/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(
        broken.join("shine.toml"),
        "metadata_schema_version = 2\ninvalid = [",
    )
    .unwrap();
    let status = fixture.run(&["update", "--verbose"]);
    assert_eq!(status.status.code(), Some(1), "{status:?}");
    assert!(
        stdout(&status).contains("Shell attention required"),
        "{status:?}"
    );
    assert!(
        String::from_utf8_lossy(&status.stderr).contains("loading active App Presets for status"),
        "{status:?}"
    );
    let update = fixture.run(&["update"]);
    assert_eq!(update.status.code(), Some(1), "{update:?}");
    assert!(
        !stdout(&update).contains("Shell attention required"),
        "{update:?}"
    );
    assert!(
        String::from_utf8_lossy(&update.stderr).contains("loading active App Presets for update"),
        "{update:?}"
    );
    assert_eq!(fs::read(&launcher).unwrap(), b"foreign replacement");
    assert_eq!(
        fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap(),
        receipt
    );
}

#[test]
fn simple_list_collapses_installed_app_files_to_their_category() {
    let fixture = Fixture::new();
    fixture.app(false);
    let uninstalled = fixture.0.join("state/presets/app/uninstalled");
    fs::create_dir_all(&uninstalled).unwrap();
    fs::write(
        uninstalled.join("shine.toml"),
        "dest = '~/.config/uninstalled'\n[[files]]\nsource = 'config.txt'\n",
    )
    .unwrap();
    fs::write(uninstalled.join("config.txt"), "not installed").unwrap();
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    fs::remove_file(fixture.0.join("destination/manual.txt")).unwrap();
    let receipt = fixture.app_manifest_bytes();
    let output = fixture.run(&["list"]);
    success(&output);
    let text = stdout(&output);
    assert!(text.contains("App Configs"), "{output:?}");
    assert_eq!(
        text.lines().filter(|line| line.trim() == "demo").count(),
        1,
        "{output:?}"
    );
    assert!(!text.contains("uninstalled"), "{output:?}");
    assert!(
        !text.contains("config.txt") && !text.contains("manual.txt"),
        "{output:?}"
    );
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    assert_eq!(
        fs::read(fixture.0.join("destination/config.txt")).unwrap(),
        b"static-v1\n"
    );
    assert!(!fixture.0.join("destination/manual.txt").exists());
}

#[test]
fn simple_list_shows_partially_installed_app_categories() {
    let fixture = Fixture::new();
    fixture.app(false);
    let metadata = fixture.0.join("state/presets/app/demo/shine.toml");
    let initial = fs::read_to_string(&metadata).unwrap();
    fs::write(
        &metadata,
        initial.replace("[[files]]\nsource = 'manual.txt'\n", ""),
    )
    .unwrap();
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    fs::write(&metadata, initial).unwrap();
    fs::write(fixture.0.join("destination/config.txt"), "user modified").unwrap();
    let receipt = fixture.app_manifest_bytes();
    let output = fixture.run(&["list"]);
    success(&output);
    let text = stdout(&output);
    assert!(text.contains("App Configs"), "{output:?}");
    assert_eq!(
        text.lines().filter(|line| line.trim() == "demo").count(),
        1,
        "{output:?}"
    );
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    assert_eq!(
        fs::read(fixture.0.join("destination/config.txt")).unwrap(),
        b"user modified"
    );
    assert!(!fixture.0.join("destination/manual.txt").exists());
}

#[test]
fn shell_catalog_lists_only_command_summaries_and_missing_runtimes() {
    let fixture = Fixture::new();
    let shell = fixture.0.join("state/presets/shell");
    let empty = shell.join("hidden-category");
    fs::create_dir(&empty).unwrap();
    let (extension, other_platform) = if cfg!(windows) {
        ("ps1", "linux")
    } else {
        ("sh", "windows")
    };
    fs::write(
        empty.join("shine.toml"),
        format!(
            "[[files]]\nsource = 'hidden.ts'\nruntime = 'bun'\nplatforms = ['{other_platform}']\n"
        ),
    )
    .unwrap();
    fs::write(empty.join("hidden.ts"), "// Unsupported command\n").unwrap();
    let text = fixture.run_stdout(&["shell", "list"]);
    assert!(text.contains("No shell preset categories found."), "{text}");
    assert!(!text.contains("hidden-category"), "{text}");

    let tools = shell.join("tools");
    fs::create_dir(&tools).unwrap();
    fs::write(
        tools.join("shine.toml"),
        format!(
            "[[files]]\nsource = 'helper.{extension}'\n[[files]]\nsource = 'runner.ts'\nruntime = 'bun'\n"
        ),
    )
    .unwrap();
    fs::write(
        tools.join(format!("helper.{extension}")),
        "# Native summary\n# Native details\n",
    )
    .unwrap();
    fs::write(tools.join("runner.ts"), "// Bun summary\n// Bun details\n").unwrap();

    let bin = fixture.0.join("bin");
    fs::create_dir(&bin).unwrap();
    for bun_available in [false, true] {
        if bun_available {
            let bun = if cfg!(windows) { "bun.exe" } else { "bun" };
            fs::write(bin.join(bun), "").unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command.args(["shell", "list"]).env("PATH", &bin);
        let output = fixture.run_command(command);
        success(&output);
        let text = stdout(&output);
        let suffix = if bun_available {
            ""
        } else {
            " [Bun not on PATH]"
        };
        let expected = format!(
            concat!(
                "Shell Preset Categories\n\n",
                "  tools  2 scripts\n",
                "    helper    Native summary\n",
                "    runner    Bun summary{}\n\n",
                "Run `shine shell info <CATEGORY>/<COMMAND>` for details (e.g. `shine shell info proxy/setproxy`).\n"
            ),
            suffix
        );
        assert!(text.contains(&expected), "{text}");
        assert!(!text.contains("hidden-category"), "{text}");
    }
}

#[test]
fn shell_catalog_summaries_align_unicode_names() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/shell/unicode");
    fs::create_dir_all(&preset).unwrap();
    #[cfg(windows)]
    let extension = "ps1";
    #[cfg(not(windows))]
    let extension = "sh";
    for name in ["abc", "猫", "e\u{301}"] {
        fs::write(
            preset.join(format!("{name}.{extension}")),
            "# First description\n# Continued description\n",
        )
        .unwrap();
    }
    let text = fixture.run_stdout(&["shell", "list"]);
    let widths: Vec<_> = text
        .lines()
        .filter_map(|line| {
            line.split_once("First description")
                .map(|(prefix, _)| console::measure_text_width(prefix))
        })
        .collect();
    assert_eq!(widths.len(), 3, "{text}");
    assert!(widths.iter().all(|width| *width == widths[0]), "{text}");
}

#[test]
fn shell_catalog_uses_active_overlay_in_both_base_modes() {
    let extension = if cfg!(windows) { "ps1" } else { "sh" };
    for external in [false, true] {
        let fixture = Fixture::new();
        let config = fixture.0.join(if external {
            "state/config.toml"
        } else {
            "home/.shine/config.toml"
        });
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(fixture.0.join("shine.config.toml"), "bad=[").unwrap();
        let run = |args: &[&str]| {
            if external {
                fixture.run(args)
            } else {
                fixture.run_implicit(args)
            }
        };
        if external {
            let proxy = fixture.0.join("state/presets/shell/proxy");
            fs::create_dir_all(&proxy).unwrap();
            fs::write(
                proxy.join("shine.toml"),
                format!("[[files]]\nsource = 'set_proxy.{extension}'\ntarget = 'setproxy'\n"),
            )
            .unwrap();
            fs::write(
                proxy.join(format!("set_proxy.{extension}")),
                "# Base description\n",
            )
            .unwrap();
        }
        let overlay = fixture.0.join("overlay");
        let proxy = overlay.join("shell/proxy");
        let extra = overlay.join("shell/review-extra");
        fs::create_dir_all(&proxy).unwrap();
        fs::create_dir_all(&extra).unwrap();
        fs::write(
            proxy.join(format!("set_proxy.{extension}")),
            "# Overlay description sentinel\n",
        )
        .unwrap();
        fs::write(
            extra.join("shine.toml"),
            format!("[[files]]\nsource = 'extra.{extension}'\ntarget = 'review-extra'\n"),
        )
        .unwrap();
        fs::write(
            extra.join(format!("extra.{extension}")),
            "# Overlay addition\n",
        )
        .unwrap();
        for with_overlay in [false, true] {
            let config_text = format!(
                "schema_version = 3\n{}",
                if with_overlay {
                    format!("presets_overlay_dir = {:?}\n", overlay.to_str().unwrap())
                } else {
                    String::new()
                }
            );
            fs::write(&config, &config_text).unwrap();
            for args in [vec!["shell", "list"], vec!["list", "--available", "shell"]] {
                let output = run(&args);
                success(&output);
                let text = stdout(&output);
                assert_eq!(text.contains("review-extra"), with_overlay, "{output:?}");
                assert_eq!(
                    text.contains("Overlay description sentinel"),
                    with_overlay,
                    "{output:?}"
                );
                assert!(text.contains("setproxy"), "{output:?}");
            }
            if with_overlay {
                for args in [
                    vec!["shell", "info", "proxy"],
                    vec!["shell", "info", "review-extra"],
                    vec!["shell", "install", "review-extra", "--dry-run"],
                ] {
                    let output = run(&args);
                    success(&output);
                    assert!(
                        stdout(&output).contains(if args[2] == "proxy" {
                            "Overlay description sentinel"
                        } else {
                            "review-extra"
                        }),
                        "{output:?}"
                    );
                }
            }
            assert_eq!(fs::read_to_string(&config).unwrap(), config_text);
            assert!(!config.with_file_name("shell-manifest.toml").exists());
        }
    }
}

#[test]
fn embedded_shell_catalog_does_not_read_invalid_trust_but_runtime_paths_still_do() {
    for (contents, error) in [
        (
            Some("unknown='TRUST_DOCUMENT_CANARY' invalid\n"),
            "parsing trust store",
        ),
        (
            Some("schema_version='TRUST_DOCUMENT_CANARY'\ngrants=[]\n"),
            "parsing trust store",
        ),
        (
            Some("schema_version = 999\ngrants = []\n"),
            "unsupported trust store schema version 999",
        ),
        (None, "trust store must be a regular file"),
    ] {
        let fixture = Fixture::new();
        fs::rename(fixture.0.join("state"), fixture.0.join("home/.shine")).unwrap();
        fs::write(fixture.0.join("shine.config.toml"), "broken=[").unwrap();
        let user_config = fixture.0.join("home/.shine/config.toml");
        let user_text = "schema_version = 3\n";
        fs::write(&user_config, user_text).unwrap();
        let commands = [vec!["shell", "list"], vec!["list", "--available", "shell"]];
        let baseline: Vec<_> = commands
            .iter()
            .map(|args| fixture.run_implicit(args))
            .collect();
        for output in &baseline {
            success(output);
            assert!(
                stdout(output).contains("Shell Preset Categories"),
                "{output:?}"
            );
        }
        let trust = fixture.0.join("home/.shine/trust.toml");
        if let Some(contents) = contents {
            fs::write(&trust, contents).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&trust, fs::Permissions::from_mode(0o600)).unwrap();
            }
        } else {
            fs::create_dir(&trust).unwrap();
        }
        for (args, baseline) in commands.iter().zip(baseline) {
            let output = fixture.run_implicit(args);
            success(&output);
            assert_eq!(output.stdout, baseline.stdout, "{output:?}");
            assert_eq!(output.stderr, baseline.stderr, "{output:?}");
        }
        assert_eq!(fs::read_to_string(&user_config).unwrap(), user_text);

        let overview = fixture.run_implicit(&["list", "--available"]);
        assert_eq!(overview.status.code(), Some(1));
        assert!(stdout(&overview).contains("Shell Preset Categories"));
        assert!(!stdout(&overview).contains("App Preset Categories"));
        assert!(String::from_utf8_lossy(&overview.stderr).contains(error));

        // The exception is only for the pristine embedded catalog, never runtime-backed sources.
        let overlay = fixture.0.join("overlay");
        fs::create_dir(&overlay).unwrap();
        for source in [
            "presets_overlay_dir = '../../overlay'",
            "presets_dir = 'presets'",
        ] {
            fs::write(&user_config, format!("{user_text}{source}\n")).unwrap();
            for args in &commands {
                let output = fixture.run_implicit(args);
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains(error),
                    "{output:?}"
                );
                assert!(
                    !String::from_utf8_lossy(&output.stderr).contains("TRUST_DOCUMENT_CANARY"),
                    "{output:?}"
                );
                assert!(
                    !stdout(&output).contains("Shell Preset Categories"),
                    "{output:?}"
                );
            }
        }
        fs::write(&user_config, user_text).unwrap();
        let install = fixture.run_implicit(&["shell", "install", "proxy", "--yes"]);
        assert_eq!(install.status.code(), Some(1), "{install:?}");
        assert!(
            String::from_utf8_lossy(&install.stderr).contains(error),
            "{install:?}"
        );
        assert!(
            !String::from_utf8_lossy(&install.stderr).contains("TRUST_DOCUMENT_CANARY"),
            "{install:?}"
        );
        assert!(!fixture.0.join("home/.shine/shell-manifest.toml").exists());
        if let Some(contents) = contents {
            assert_eq!(fs::read_to_string(&trust).unwrap(), contents);
        } else {
            assert!(trust.is_dir());
            assert_eq!(fs::read_dir(&trust).unwrap().count(), 0);
        }
    }
}

#[test]
fn global_generator_notices_escape_labels_and_keep_failure_exit_and_column_alignment() {
    let fixture = Fixture::installed_app_with_generator();
    let preset = fixture.0.join("state/presets/app/demo");
    let label = "manual\nFORGED\r\t\u{1b}中文";
    let metadata = fs::read_to_string(preset.join("shine.toml"))
        .unwrap()
        .replace(
            "source = 'manual.txt'",
            &format!(
                "source = 'manual.txt'\ndisplay_name = {}",
                toml::Value::String(label.into())
            ),
        );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::write(preset.join("generate.ts"), format!(
        "await Bun.write({:?}, 'ran'); process.stderr.write('PRIVATE_DETAIL'); process.exit(9);\n",
        fixture.0.join("generator-ran").to_str().unwrap())).unwrap();
    let manifest = fixture.app_manifest_bytes();
    for trusted in [false, true] {
        if trusted {
            success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        }
        for args in [
            vec!["update", "--run-generators"],
            vec!["update", "--verbose", "--diff", "--run-generators"],
        ] {
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            let text = stdout(&output);
            assert!(!stderr.contains("\nFORGED") && !stderr.contains("PRIVATE_DETAIL"));
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.contains("\nFORGED") && !text.contains("PRIVATE_DETAIL"),
                "{text:?}"
            );
            assert!(!text.contains("Nothing to update."));
            if !args.contains(&"--diff") {
                assert_eq!(stderr.matches("Error:").count(), 1, "{stderr}");
                assert!(stderr.contains("manual.txt"));
                assert_eq!(stderr.contains("shine trust grant app/demo"), !trusted);
            } else {
                assert!(stderr.contains("one or more App generators could not be evaluated"));
                assert!(
                    text.contains(r"! manual\nFORGED\r\t\u{1b}中文: generator"),
                    "{text:?}"
                );
                let columns: Vec<_> = text
                    .lines()
                    .filter_map(|line| line.split_once("  →  "))
                    .map(|(prefix, _)| console::measure_text_width(prefix))
                    .collect();
                assert_eq!(columns.len(), 2, "{text}");
                assert_eq!(columns[0], columns[1], "{text}");
            }
        }
        assert_eq!(fixture.0.join("generator-ran").exists(), trusted);
    }
    fixture.assert_manual_app_unchanged(&manifest, &metadata);
}

#[test]
fn global_manual_refresh_hints_preserve_source_identity_without_copying_controls() {
    let fixture = Fixture::new();
    fixture.app(true);
    let preset = fixture.0.join("state/presets/app/demo");
    let source = if cfg!(unix) {
        "manual\nFORGED\r\t\u{1b}.txt"
    } else {
        "manual 中文.txt"
    };
    let metadata = fs::read_to_string(preset.join("shine.toml"))
        .unwrap()
        .replace(
            "source = 'manual.txt'",
            &format!(
                "source = {}\ntarget = 'manual.txt'",
                toml::Value::String(source.into())
            ),
        );
    fs::rename(preset.join("manual.txt"), preset.join(source)).unwrap();
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    // Install its fallback with the generator disabled, retaining the exact source identity.
    let config = fixture.0.join("state/config.toml");
    let enabled = fs::read(&config).unwrap();
    fs::write(&config, "schema_version = 3\n").unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    fs::write(config, enabled).unwrap();
    let manifest = fixture.app_manifest_bytes();
    let deferred = fixture.run(&["update"]);
    success(&deferred);
    assert!(!fixture.0.join("generator-ran").exists());
    for args in [
        vec!["update", "--run-generators"],
        vec!["update", "--verbose", "--run-generators"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = stdout(&output);
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!text.contains("\nFORGED"), "{text:?}");
        if cfg!(unix) {
            assert!(text.contains("original category and source arguments (control characters; copyable command omitted)"), "{text}");
            assert!(!text.contains("`shine app refresh demo"));
        } else {
            assert!(
                text.contains("`shine app refresh demo 'manual 中文.txt'`"),
                "{text}"
            );
        }
        assert!(!text.contains("shine upgrade app/demo"));
    }
    assert!(fixture.0.join("generator-ran").exists());
    fixture.assert_manual_app_unchanged(&manifest, &metadata);
    assert!(preset.join(source).exists());
}

#[tokio::test]
async fn sys_info_hides_split_dns_receipt_detail_and_keeps_status() {
    let fixture = Fixture::new();
    let os = cli::sys::detect_os_id().await.unwrap();
    let state = fixture.0.join("state");
    let preset = state.join("presets/sys").join(&os);
    fs::create_dir_all(&preset).unwrap();
    fs::write(
        preset.join("shine.toml"),
        "version=2\n[[items]]\nid='demo'\nlabel='DNS demo'\nmode='managed'\ndriver='split-dns'\nrequires_admin=true\nrequired_env=['DOMAIN','SERVERS']\n[items.config]\ndomain_env='DOMAIN'\nservers_env='SERVERS'\n",
    )
    .unwrap();
    fs::write(
        state.join("shine.env.toml"),
        "DOMAIN='new.invalid'\nSERVERS='127.0.0.2'\n",
    )
    .unwrap();
    let receipt = format!(
        r#"schema_version=1
[[entries]]
os_id={os:?}
item_id='demo'
label='DNS demo'
status='updated'
detail='old.invalid -> 127.0.0.1'
updated_at='1'
managed=true
profile_enabled=false
[entries.receipt]
driver='split-dns'
version=1
os_id={os:?}
item_id='demo'
domain='old.invalid'
servers=['127.0.0.1']
resource='.old.invalid'
"#
    );
    let manifest = state.join("sys-manifest.toml");
    fs::write(&manifest, &receipt).unwrap();
    for args in [
        &["sys", "info", "demo"][..],
        &["sys", "info", "demo", "--diff"],
        &["info", "sys/demo", "--diff"],
    ] {
        let output = fixture.run(args);
        success(&output);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = stdout(&output);
        assert!(
            text.contains("Last Status    updated") && text.contains("Resource"),
            "{text}"
        );
        for value in ["old.invalid", "new.invalid", "127.0.0.1", "127.0.0.2"] {
            assert!(!text.contains(value), "{args:?}: {text}");
        }
        if args.contains(&"--diff") && text.contains("Resource missing") {
            assert!(
                text.contains("domain changed") && text.contains("server list changed"),
                "{text}"
            );
        }
        assert_eq!(fs::read_to_string(&manifest).unwrap(), receipt);
        assert!(!state.join("sys-operation-journal.toml").exists());
    }
}

#[tokio::test]
async fn global_sys_change_details_escape_recorded_values_without_touching_resources() {
    let fixture = Fixture::new();
    let os_id = cli::sys::detect_os_id().await.unwrap();
    let preset = fixture.0.join("state/presets/sys").join(&os_id);
    fs::create_dir_all(&preset).unwrap();
    fs::write(fixture.0.join("state/config.toml"), "schema_version=3\n[env]\nPRIVATE_DNS_DOMAIN='example.test'\nPRIVATE_DNS_SERVERS='1.1.1.1'\n").unwrap();
    fs::write(preset.join("shine.toml"), "version=2\n[[items]]\nid='demo'\nlabel='DNS demo'\nmode='managed'\ndriver='split-dns'\nrequired_env=['PRIVATE_DNS_DOMAIN','PRIVATE_DNS_SERVERS']\n[items.config]\ndomain_env='PRIVATE_DNS_DOMAIN'\nservers_env='PRIVATE_DNS_SERVERS'\n").unwrap();
    let old = toml::Value::String("old\nFORGED\r\t\u{1b}".into()).to_string();
    let receipt = format!(
        "schema_version=1\n[[entries]]\nos_id={os_id:?}\nitem_id='demo'\nlabel='DNS demo'\nstatus='updated'\nupdated_at='1'\nmanaged=true\n[entries.receipt]\ndriver='split-dns'\nversion=1\nos_id={os_id:?}\nitem_id='demo'\ndomain={old}\nservers=['8.8.8.8']\nresource={old}\n"
    );
    fs::write(fixture.0.join("state/sys-manifest.toml"), &receipt).unwrap();
    for args in [vec!["update", "--diff"], vec!["update", "--verbose"]] {
        let output = fixture.run(&args);
        success(&output);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = stdout(&output);
        assert!(
            text.contains("check incomplete")
                || text.contains("Resource missing")
                || text.contains("Present, update available"),
            "{text}"
        );
        assert!(!text.contains("FORGED") && !text.contains("8.8.8.8"));
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!text.contains("\nFORGED"));
    }
    assert_eq!(
        fs::read_to_string(fixture.0.join("state/sys-manifest.toml")).unwrap(),
        receipt
    );
    assert!(!fixture.0.join("state/operations").exists());
}

#[test]
fn targeted_update_encodes_relocation_rows_and_preserves_installed_files() {
    let fixture = Fixture::new();
    fixture.app(false);
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let manifest = fixture.app_manifest_bytes();
    let metadata = fixture.0.join("state/presets/app/demo/shine.toml");
    let original = fs::read_to_string(&metadata).unwrap();
    let name = if cfg!(unix) {
        "new\nFORGED\r\t\u{1b}中文"
    } else {
        "new中文"
    };
    let destination = fixture.0.join(name);
    let changed = original.replace(
        &format!("{:?}", fixture.0.join("destination").to_str().unwrap()),
        &toml::Value::String(destination.to_str().unwrap().into()).to_string(),
    );
    assert_ne!(original, changed);
    fs::write(&metadata, &changed).unwrap();
    for args in [
        vec!["update", "app/demo"],
        vec!["update", "--diff"],
        vec!["update", "--verbose", "--diff"],
    ] {
        let output = fixture.run(&args);
        success(&output);
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = stdout(&output);
        assert!(
            text.contains("destination:") && text.contains("content: unchanged"),
            "{text:?}"
        );
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!text.contains("\nFORGED"), "{text:?}");
        if cfg!(unix) {
            assert!(text.contains(r"new\nFORGED\r\t\u{1b}中文"));
        }
    }
    assert_eq!(fixture.app_manifest_bytes(), manifest);
    assert_eq!(
        fs::read_to_string(fixture.0.join("destination/config.txt")).unwrap(),
        "static-v1\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("destination/manual.txt")).unwrap(),
        "manual-v1\n"
    );
    assert!(!destination.exists());
    assert_eq!(fs::read_to_string(&metadata).unwrap(), changed);
}

#[test]
fn generator_failure_notices_encode_renamed_source_and_remain_read_only() {
    let fixture = Fixture::installed_app_with_generator();
    let preset = fixture.0.join("state/presets/app/demo");
    let name = if cfg!(unix) {
        "manual\nFORGED\r\t\u{1b}.txt"
    } else {
        "manual中文.txt"
    };
    let metadata = fs::read_to_string(preset.join("shine.toml"))
        .unwrap()
        .replace(
            "source = 'manual.txt'",
            &format!(
                "source = {}\ntarget = 'manual.txt'",
                toml::Value::String(name.into())
            ),
        );
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    fs::rename(preset.join("manual.txt"), preset.join(name)).unwrap();
    fs::write(preset.join("generate.ts"), format!(
        "await Bun.write({:?}, 'ran'); process.stderr.write('PRIVATE_GENERATOR_DETAIL'); process.exit(9);\n",
        fixture.0.join("generator-ran").to_str().unwrap())).unwrap();
    let manifest = fixture.app_manifest_bytes();
    for trusted in [false, true] {
        if trusted {
            success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        }
        for command in ["info", "update"] {
            // Selecting a static sibling still reports every category-scoped evaluation failure.
            let output = fixture.run(&[command, "app/demo/config.txt", "--run-generators"]);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let err = String::from_utf8_lossy(&output.stderr);
            let text = format!("{}{err}", stdout(&output));
            if command == "update" {
                assert!(
                    err.contains(if trusted {
                        "Generator evaluation failed"
                    } else {
                        "requires generator trust"
                    }),
                    "{text}"
                );
                assert!(
                    !err.contains("one or more App generators could not be evaluated"),
                    "{text}"
                );
            } else {
                assert!(
                    err.contains("one or more App generators could not be evaluated"),
                    "{text}"
                );
                assert!(text.contains(if trusted {
                    "generator evaluation failed"
                } else {
                    "generator trust required"
                }));
            }
            assert!(!text.contains("PRIVATE_GENERATOR_DETAIL"));
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(!text.contains("\nFORGED"), "{text:?}");
            if cfg!(unix) {
                assert!(text.contains(r"manual\nFORGED\r\t\u{1b}.txt"));
            }
            assert!(!text.contains("No update available"));
        }
        assert_eq!(fixture.0.join("generator-ran").exists(), trusted);
    }
    fixture.assert_manual_app_unchanged(&manifest, &metadata);
}

#[test]
fn update_query_generator_failure_survives_category_grouping() {
    let fixture = Fixture::installed_app_with_generator();
    let meta = fixture.0.join("state/presets/app/demo/shine.toml");
    let original = fs::read_to_string(&meta).unwrap();
    assert!(original.contains("list_mode = 'files'"));
    let receipt = fixture.app_manifest_bytes();
    let personal = fixture.0.join("destination/config.txt");
    fs::write(&personal, "personal change").unwrap();
    for mode in ["category", "files"] {
        fs::write(
            &meta,
            original.replace("list_mode = 'files'", &format!("list_mode = '{mode}'")),
        )
        .unwrap();
        for flags in [
            &[][..],
            &["--diff"],
            &["--verbose"],
            &["--verbose", "--diff"],
        ] {
            let mut args = vec!["update", "--run-generators"];
            args.extend_from_slice(flags);
            let out = fixture.run(&args);
            let combined = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
            assert_eq!(out.status.code(), Some(1), "{args:?} {mode}: {combined}");
            assert!(combined.contains("generator trust"), "{combined}");
            assert!(!combined.contains("Nothing to update."), "{combined}");
        }
    }
    assert_eq!(receipt, fixture.app_manifest_bytes());
    assert_eq!(fs::read(personal).unwrap(), b"personal change");
    assert!(!fixture.0.join("generator-ran").exists());
}

#[test]
fn update_query_qualified_shell_ignores_unrelated_app_metadata_but_keeps_aliases() {
    let fixture = Fixture::new();
    let preset = fixture.write_shell_tool("tools", "# original\n");
    success(&fixture.run(&["trust", "grant", "shell/tools/tool", "--yes"]));
    success(&fixture.run(&["shell", "install", "tools", "--yes"]));
    fs::write(preset.join(Fixture::TOOL_SCRIPT), "# updated\n").unwrap();
    fixture.app(false);
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let app = fixture.0.join("state/presets/app/demo");
    let meta = app.join("shine.toml");
    let aliased = fs::read_to_string(&meta).unwrap().replace(
        "source = 'config.txt'",
        "source = 'config.txt'\ndisplay_name = 'shell/alias'",
    );
    fs::write(&meta, aliased).unwrap();
    fs::write(app.join("config.txt"), "app update\n").unwrap();
    let alias = fixture.run(&["update", "shell/alias"]);
    success(&alias);
    assert!(stdout(&alias).contains("+app update"), "{alias:?}");

    fs::write(meta, "metadata_schema_version = [").unwrap();
    let receipts = fixture.0.join("state/shell-manifest.toml");
    let before = fs::read(&receipts).unwrap();
    for target in ["shell/tools", "shell/tools/tool"] {
        let out = fixture.run(&["update", target]);
        success(&out);
        assert!(stdout(&out).contains("+# updated"), "{out:?}");
    }
    assert_eq!(fs::read(receipts).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn static_app_blocks_final_links_without_following_or_restoring_them() {
    use std::os::unix::fs::symlink;

    for backup in [false, true] {
        let f = Fixture::new();
        f.app(false);
        let real = f.0.join("real");
        fs::create_dir(&real).unwrap();
        symlink(&real, f.0.join("destination")).unwrap();
        let dest = real.join("config.txt");
        if backup {
            fs::write(&dest, "original").unwrap();
        }
        success(&f.run(&["app", "install", "demo", "--yes"]));
        let receipt = f.app_manifest_bytes();
        let other = f.0.join("private");
        fs::rename(&dest, &other).unwrap();
        symlink(&other, &dest).unwrap();
        fs::write(f.0.join("state/presets/app/demo/config.txt"), "new").unwrap();

        for content in [Some("static-v1\n"), Some("private edits"), None] {
            match content {
                Some(text) => fs::write(&other, text).unwrap(),
                None => fs::remove_file(&other).unwrap(),
            }
            for args in [
                &["update"][..],
                &["update", "--diff"],
                &["update", "app/demo", "--diff"],
            ] {
                let text = f.run_stdout(args);
                assert!(
                    text.contains("symbolic link")
                        && !text.contains("destination missing")
                        && !text.contains("shine upgrade app/demo")
                        && !text.contains("Review restoration")
                        && !text.contains("private edits"),
                    "{text}"
                );
            }
            for args in [
                &["upgrade", "app/demo", "--yes"][..],
                &["app", "install", "demo", "--replace-managed", "--yes"],
            ] {
                let out = f.run(args);
                assert!(!out.status.success(), "{out:?}");
            }
            assert_eq!(fs::read_link(&dest).unwrap(), other);
            assert_eq!(fs::read_to_string(&other).ok().as_deref(), content);
            assert_eq!(f.app_manifest_bytes(), receipt);
            assert_eq!(
                fs::read_to_string(real.join("config.txt.shine.bak"))
                    .ok()
                    .as_deref(),
                backup.then_some("original")
            );
        }
        fs::remove_file(&dest).unwrap();
        fs::write(&dest, "static-v1\n").unwrap();
        success(&f.run(&["upgrade", "app/demo", "--yes"]));
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }
}

#[test]
fn app_info_prefers_upgrade_for_missing_static_sibling() {
    for (partial, expand) in [(false, false), (true, false), (true, true)] {
        let f = if partial {
            let f = Fixture::new();
            f.app(true);
            f
        } else {
            Fixture::installed_app_with_generator()
        };
        let dir = f.0.join("state/presets/app/demo");
        let meta = dir.join("shine.toml");
        let mut settings = fs::read_to_string(&meta)
            .unwrap()
            .replace("auto = false", "auto = true");
        if partial {
            settings = settings.replace(
                "source = 'config.txt'",
                "source = 'config.txt'\ninstall_mode='json-merge'\nmanaged_keys=['x']",
            );
            fs::write(dir.join("config.txt"), br#"{"x":1}"#).unwrap();
        }
        fs::write(&meta, settings).unwrap();
        fs::write(f.0.join("state/config.toml"), "schema_version=3\n").unwrap();
        let missing = f.0.join("destination/config.txt");
        if partial {
            f.run_stdout(&["install", "app/demo", "--yes"]);
            fs::write(&missing, br#"{"personal":4}"#).unwrap();
            if expand {
                let old = fs::read_to_string(&meta).unwrap();
                fs::write(&meta, old.replace("['x']", "['x','y','personal']")).unwrap();
                fs::write(dir.join("config.txt"), br#"{"x":1,"y":2,"personal":8}"#).unwrap();
            }
        } else {
            fs::remove_file(&missing).unwrap();
        }
        fs::write(dir.join("manual.txt"), "fallback").unwrap();
        for args in [
            &["app", "info", "demo"][..],
            &["update", "app/demo/config.txt"],
        ] {
            let text = f.run_stdout(args);
            assert!(
                text.contains("shine upgrade app/demo") && !text.contains("shine install"),
                "{text}"
            );
            if partial {
                assert!(text.contains("missing managed keys"), "{text}");
            }
        }
        f.run_stdout(&["upgrade", "app/demo", "--yes"]);
        let bytes = fs::read(missing).unwrap();
        if partial {
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                if expand {
                    serde_json::json!({"x":1,"y":2,"personal":4})
                } else {
                    serde_json::json!({"x":1,"personal":4})
                }
            );
        } else {
            assert_eq!(bytes, b"static-v1\n");
        }
        assert_eq!(
            fs::read(f.0.join("destination/manual.txt")).unwrap(),
            b"manual-v1\n"
        );
        assert!(!f.0.join("generator-ran").exists());
    }
}

fn assert_restore_privilege_conflict(f: &Fixture) {
    let meta = f.0.join("state/presets/app/demo/shine.toml");
    let settings = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        settings.replace(
            "source = 'config.txt'",
            "source = 'config.txt'\nrequires_admin=true",
        ),
    )
    .unwrap();
    for args in [
        &["app", "info", "demo"][..],
        &["update", "app/demo/config.txt"],
        &["update", "app/demo"],
        &["update"],
    ] {
        let text = f.run_stdout(args);
        assert!(
            text.contains("original administrator requirements")
                && !text.contains("shine install")
                && !text.contains("shine upgrade app/demo"),
            "{text}"
        );
    }
    let preview = f.run(&["install", "app/demo", "--dry-run"]);
    assert!(
        !preview.status.success()
            && String::from_utf8_lossy(&preview.stderr).contains("managed keys"),
        "{preview:?}"
    );
    fs::write(meta, settings).unwrap();
}

#[test]
fn missing_managed_keys_require_the_original_privilege() {
    let f = Fixture::new();
    f.app(false);
    let dir = f.0.join("state/presets/app/demo");
    let meta = dir.join("shine.toml");
    let settings = fs::read_to_string(&meta).unwrap().replace(
        "source = 'config.txt'",
        "source = 'config.txt'\ninstall_mode='json-merge'\nmanaged_keys=['x']",
    );
    fs::write(&meta, &settings).unwrap();
    fs::write(dir.join("config.txt"), br#"{"x":1}"#).unwrap();
    f.run_stdout(&["install", "app/demo", "--yes"]);
    let dest = f.0.join("destination/config.txt");
    let personal = br#"{"personal":4}"#;
    fs::write(&dest, personal).unwrap();
    let before = f.app_manifest_bytes();
    assert_restore_privilege_conflict(&f);
    assert_eq!(f.app_manifest_bytes(), before);
    assert_eq!(fs::read(dest).unwrap(), personal);
}

#[test]
fn missing_static_app_is_reported_before_restore_and_keeps_original_backup() {
    for backup in [false, true] {
        let f = Fixture::new();
        f.app(false);
        let dest = f.0.join("destination/config.txt");
        if backup {
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(&dest, "original").unwrap();
        }
        success(&f.run(&["app", "install", "demo", "--yes"]));
        for desired in ["static-v1\n", "static-v2\n"] {
            let before = f.app_manifest_bytes();
            fs::remove_file(&dest).unwrap();
            fs::write(f.0.join("state/presets/app/demo/config.txt"), desired).unwrap();
            if !backup && desired == "static-v1\n" {
                assert_restore_privilege_conflict(&f);
            }
            for args in [
                &["update"][..],
                &["update", "--diff"],
                &["update", "--verbose"],
                &["update", "app/demo"],
                &["update", "app/demo/config.txt", "--verbose"],
            ] {
                let text = f.run_stdout(args);
                assert!(
                    text.contains("destination missing") && text.contains("shine upgrade app/demo"),
                    "{args:?} {text}"
                );
                assert!(!dest.exists());
                assert_eq!(f.app_manifest_bytes(), before);
            }
            success(&f.run(&["upgrade", "app/demo", "--yes"]));
            assert_eq!(fs::read_to_string(&dest).unwrap(), desired);
        }
        success(&f.run(&["app", "uninstall", "demo", "--yes"]));
        if backup {
            assert_eq!(fs::read(&dest).unwrap(), b"original");
        } else {
            assert!(!dest.exists());
        }
    }
}

#[test]
fn update_query_reports_only_user_modified_files_that_would_relocate() {
    let fixture = Fixture::new();
    fixture.app(false);
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    let directory = fixture.0.join("destination");
    let relocated = fixture.0.join("new-settings");
    let meta = fixture.0.join("state/presets/app/demo/shine.toml");
    let original = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        original.replace(
            "source = 'config.txt'",
            &format!(
                "source = 'config.txt'\ndest = {:?}",
                relocated.to_str().unwrap()
            ),
        ),
    )
    .unwrap();
    for name in ["config.txt", "manual.txt"] {
        fs::write(directory.join(name), "personal edits").unwrap();
    }
    for args in [
        &["update"][..],
        &["update", "--diff"],
        &["update", "--verbose"],
        &["update", "app/demo"],
    ] {
        let text = fixture.run_stdout(args);
        let skipped = text
            .lines()
            .filter(|line| line.contains("relocation skipped"))
            .collect::<Vec<_>>();
        assert_eq!(skipped.len(), 1, "{args:?}: {text}");
        assert_eq!(
            text.contains("Local changes preserved"),
            args.contains(&"app/demo")
        );
        assert!(!text.contains("personal edits"));
        assert!(skipped[0].contains("demo/config.txt"), "{text}");
        assert!(
            !text.contains("Nothing to update.") && !text.contains("Run `shine upgrade"),
            "{text}"
        );
    }
    assert!(!relocated.exists());
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    for name in ["config.txt", "manual.txt"] {
        assert_eq!(fs::read(directory.join(name)).unwrap(), b"personal edits");
    }
}

#[test]
fn targeted_generator_notices_follow_selected_resources() {
    let fixture = Fixture::installed_app_with_generator();
    let shell = fixture.0.join("state/presets/shell/tools");
    fs::create_dir_all(&shell).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    fs::write(
        shell.join("shine.toml"),
        format!("[[files]]\nsource = '{script}'\ntarget = 'review-tool'\n"),
    )
    .unwrap();
    fs::write(shell.join(script), "# Never executed\n").unwrap();
    success(&fixture.run(&["trust", "grant", "shell/tools/review-tool", "--yes"]));
    success(&fixture.run(&["shell", "install", "tools", "--yes"]));
    let paths = [
        "state/app-manifest.toml",
        "state/shell-manifest.toml",
        "destination/config.txt",
        "destination/manual.txt",
    ];
    let before: Vec<_> = paths
        .iter()
        .map(|p| fs::read(fixture.0.join(p)).unwrap())
        .collect();
    for target in [
        "shell/tools",
        "shell/tools/review-tool",
        "review-tool",
        "app/demo/config.txt",
        "config.txt",
    ] {
        for command in ["info", "update"] {
            let output = fixture.run(&[command, target]);
            success(&output);
            let text = stdout(&output);
            assert!(!text.contains("not evaluated"), "{output:?}");
            assert!(!text.contains("--run-generators"), "{output:?}");
            if command == "update" {
                assert!(
                    text.contains(&format!("No update available for {target}.")),
                    "{output:?}"
                );
            }
        }
    }
    for target in ["app/demo", "app/demo/manual.txt", "manual.txt"] {
        for command in ["info", "update"] {
            let output = fixture.run(&[command, target]);
            success(&output);
            let text = stdout(&output);
            assert!(
                text.contains("Generated configuration was not evaluated"),
                "{output:?}"
            );
            assert!(!text.contains("No update available"), "{output:?}");
        }
    }
    for command in ["info", "update"] {
        let output = fixture.run(&[command, "shell/tools/review-tool", "--run-generators"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("--run-generators requires an App target"),
            "{output:?}"
        );
    }
    assert!(!fixture.0.join("generator-ran").exists());
    for (path, bytes) in paths.iter().zip(before) {
        assert_eq!(fs::read(fixture.0.join(path)).unwrap(), bytes);
    }
}

#[test]
fn targeted_update_keeps_generator_failures_out_of_no_update_footer() {
    let fixture = Fixture::installed_app_with_generator();
    let preset = fixture.0.join("state/presets/app/demo");
    fs::write(
        preset.join("generate.ts"),
        format!(
            "await Bun.write({:?}, 'ran'); throw new Error('targeted evaluation failure');\n",
            fixture.0.join("generator-ran").to_str().unwrap()
        ),
    )
    .unwrap();
    let paths = [
        "state/app-manifest.toml",
        "destination/config.txt",
        "destination/manual.txt",
    ];
    let before: Vec<_> = paths
        .iter()
        .map(|p| fs::read(fixture.0.join(p)).unwrap())
        .collect();
    for trusted in [false, true] {
        if trusted {
            success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        }
        // Explicit evaluation stays category-scoped, including failures in an unselected sibling.
        for target in ["app/demo", "app/demo/manual.txt", "app/demo/config.txt"] {
            for command in ["info", "update"] {
                let output = fixture.run(&[command, target, "--run-generators"]);
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                let text = stdout(&output);
                let err = String::from_utf8_lossy(&output.stderr);
                if command == "update" {
                    assert!(
                        err.contains("manual.txt")
                            && err.contains(if trusted {
                                "Generator evaluation failed"
                            } else {
                                "requires generator trust"
                            }),
                        "{output:?}"
                    );
                    assert!(
                        !err.contains("one or more App generators could not be evaluated"),
                        "{err}"
                    );
                } else {
                    assert!(
                        text.contains(if trusted {
                            "generator evaluation failed"
                        } else {
                            "generator trust required"
                        }),
                        "{output:?}"
                    );
                    assert!(
                        err.contains("one or more App generators could not be evaluated"),
                        "{err}"
                    );
                }
                assert!(!text.contains("No update available"), "{output:?}");
            }
        }
        assert_eq!(fixture.0.join("generator-ran").exists(), trusted);
    }
    fs::write(preset.join("config.txt"), "static-v2\n").unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    for target in ["app/demo", "app/demo/config.txt"] {
        for verbose in [false, true] {
            let mut args = vec!["update", target, "--run-generators"];
            if verbose {
                args.push("--verbose");
            }
            let mixed = fixture.run(&args);
            assert_eq!(mixed.status.code(), Some(1), "{mixed:?}");
            let text = stdout(&mixed);
            assert!(
                text.contains("update available")
                    && text.contains("-static-v1")
                    && text.contains("+static-v2"),
                "{mixed:?}"
            );
            let err = String::from_utf8_lossy(&mixed.stderr);
            assert!(
                err.contains("manual.txt")
                    && err.contains("Generator evaluation failed")
                    && err.contains("generator exited with 1"),
                "{mixed:?}"
            );
            assert!(
                !err.contains("shine trust inspect") && !text.contains("No update available"),
                "{mixed:?}"
            );
        }
    }
    fs::write(preset.join("config.txt"), "static-v1\n").unwrap();
    fs::write(preset.join("generate.ts"), "console.log('manual-v1');\n").unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    let current = fixture.run(&["update", "app/demo", "--run-generators"]);
    success(&current);
    assert!(
        stdout(&current).contains("No update available for app/demo."),
        "{current:?}"
    );
    for (path, bytes) in paths.iter().zip(before) {
        assert_eq!(fs::read(fixture.0.join(path)).unwrap(), bytes);
    }
    // User edits take precedence in file status, but the sibling generator still failed.
    fs::write(fixture.0.join("destination/manual.txt"), b"user edit").unwrap();
    fs::write(
        preset.join("generate.ts"),
        "throw new Error('sibling failed');",
    )
    .unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    let output = fixture.run(&["update", "app/demo/config.txt", "--run-generators"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("manual.txt"),
        "{output:?}"
    );
    assert!(
        !stdout(&output).contains("No update available"),
        "{output:?}"
    );
    assert_eq!(
        fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
        b"user edit"
    );
}

#[test]
fn update_version_check_failure_never_claims_everything_is_current() {
    for pending in [false, true] {
        let fixture = Fixture::new();
        if pending {
            fixture.app(false);
            success(&fixture.run(&["app", "install", "demo", "--yes"]));
            fs::write(
                fixture.0.join("state/presets/app/demo/config.txt"),
                "static-v2\n",
            )
            .unwrap();
        }
        // A local read error prevents network access and exercises the real failure path.
        let cache = fixture.0.join("state/update-check.json");
        fs::remove_file(&cache).unwrap();
        fs::create_dir(&cache).unwrap();
        let output = fixture.run(&["update"]);
        success(&output);
        let text = stdout(&output);
        assert!(!text.contains("Nothing to update."), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("warning: skipped shine version check: failed to read update cache"),
            "{output:?}"
        );
        if pending {
            assert!(
                text.contains("App Configs") && text.contains("demo"),
                "{output:?}"
            );
            assert!(
                !text.contains("No configuration updates found"),
                "{output:?}"
            );
            assert_eq!(
                fs::read(fixture.0.join("destination/config.txt")).unwrap(),
                b"static-v1\n"
            );
        } else {
            assert!(
                text.contains("No configuration updates found; Shine version check incomplete."),
                "{output:?}"
            );
        }
    }
    let fixture = Fixture::new();
    let output = fixture.run(&["update"]);
    success(&output);
    assert!(stdout(&output).contains("Nothing to update."), "{output:?}");
}

#[test]
fn generator_summary_preserves_unknown_trust_and_failure_states() {
    let fixture = Fixture::installed_app_with_generator();
    let receipt = fixture.app_manifest_bytes();
    for (options, expected, code) in [
        (vec![], "generator not evaluated", 0),
        (vec!["--run-generators"], "generator trust required", 1),
    ] {
        for diff in [false, true] {
            let mut args = vec!["update", "--verbose"];
            args.extend_from_slice(&options);
            if diff {
                args.push("--diff");
            }
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            let text = stdout(&output);
            let unit = if diff { "file" } else { "category" };
            assert!(
                text.contains(&format!("1 {unit}: {expected}")),
                "{output:?}"
            );
            assert!(!text.contains("user-modified"), "{output:?}");
            assert!(!fixture.0.join("generator-ran").exists());
        }
    }
    fs::write(
        fixture.0.join("state/presets/app/demo/generate.ts"),
        "throw new Error('fixture generator failure');\n",
    )
    .unwrap();
    success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
    for diff in [false, true] {
        let mut args = vec!["update", "--verbose", "--run-generators"];
        if diff {
            args.push("--diff");
        }
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let unit = if diff { "file" } else { "category" };
        assert!(
            stdout(&output).contains(&format!("1 {unit}: generator evaluation failed")),
            "{output:?}"
        );
        assert!(!stdout(&output).contains("user-modified"), "{output:?}");
    }
    let metadata = fixture.0.join("state/presets/app/demo/shine.toml");
    fs::write(&metadata, fs::read_to_string(&metadata).unwrap().replace(
        "source = 'config.txt'\n",
        "source = 'config.txt'\ngenerator = { script = 'generate.ts', runtime = 'bun', when_env = 'ENABLE', env = [{ source = 'ENABLE', sensitivity = 'plain' }], auto = false }\n",
    )).unwrap();
    for (args, expected) in [
        (
            vec!["update", "--verbose"],
            "1 category: generator not evaluated",
        ),
        (
            vec!["update", "--verbose", "--diff"],
            "2 files: generator not evaluated",
        ),
    ] {
        let output = fixture.run(&args);
        success(&output);
        assert!(stdout(&output).contains(expected), "{output:?}");
    }
    fs::write(fixture.0.join("destination/config.txt"), b"user edit\n").unwrap();
    let output = fixture.run(&["update", "--verbose", "--diff"]);
    success(&output);
    assert!(stdout(&output).contains("1 user-modified"), "{output:?}");
    assert!(
        stdout(&output).contains("1 file: generator not evaluated"),
        "{output:?}"
    );
    assert_eq!(
        fs::read(fixture.0.join("destination/config.txt")).unwrap(),
        b"user edit\n"
    );
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    assert_eq!(
        fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
        b"manual-v1\n"
    );
}

#[test]
fn update_names_only_layers_contributing_to_the_blocked_app() {
    let fixture = Fixture::installed_app_with_generator();
    let overlay = fixture.0.join("overlay");
    let unrelated = overlay.join("shell/unrelated");
    fs::create_dir_all(&unrelated).unwrap();
    fs::write(unrelated.join("notes.txt"), "unrelated").unwrap();
    fs::write(
        fixture.0.join("state/config.toml"),
        format!(
            "schema_version = 3\npresets_overlay_dir = {:?}\n[env]\nENABLE = '1'\n",
            overlay.to_str().unwrap()
        ),
    )
    .unwrap();
    let check = |reason: &str| {
        let result = fixture.run(&["update", "--run-generators"]);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains(&format!("Error: app/demo {reason}. Could not check 1 file")),
            "{stderr}"
        );
        assert!(!fixture.0.join("generator-ran").exists());
    };
    check("uses an external preset source and requires generator trust");

    let app_overlay = overlay.join("app/demo");
    fs::create_dir_all(&app_overlay).unwrap();
    fs::write(app_overlay.join("config.txt"), "only a data file").unwrap();
    check("uses external preset and overlay files and requires generator trust");

    let base = fixture.0.join("state/presets/app/demo");
    for name in ["manual.txt", "generate.ts", "shine.toml"] {
        fs::copy(base.join(name), app_overlay.join(name)).unwrap();
    }
    check("includes overlay files and requires generator trust");
}

#[test]
fn verbose_generator_lint_hint_requires_a_complete_source_tree() {
    let fixture = Fixture::installed_app_with_generator();
    let base = fixture
        .0
        .join("state")
        .join("presets")
        .join("app")
        .join("demo");
    let review = |target: Option<&str>| {
        let mut args = vec!["update"];
        args.extend(target);
        args.extend(["--run-generators", "--verbose"]);
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("Generator  generate.ts") && error.contains("generate.ts:"),
            "{error}"
        );
        error
    };
    let single_source = review(Some("demo"));
    let command = single_source
        .lines()
        .find(|line| line.trim_start().starts_with("shine preset lint "))
        .unwrap()
        .trim();
    assert_hint_argv(
        command,
        &[
            "shine",
            "preset",
            "lint",
            base.to_str().unwrap(),
            "--format",
            "json",
        ],
    );

    // Linting just the overlay cannot resolve the base generator referenced by its metadata.
    let overlay = fixture.0.join("overlay");
    let category = overlay.join("app/demo");
    fs::create_dir_all(&category).unwrap();
    fs::rename(base.join("shine.toml"), category.join("shine.toml")).unwrap();
    fs::write(
        fixture.0.join("state/config.toml"),
        format!(
            "schema_version = 3\npresets_overlay_dir = {:?}\n[env]\nENABLE = '1'\n",
            overlay.to_str().unwrap()
        ),
    )
    .unwrap();
    for target in [Some("demo"), None] {
        let mixed = review(target);
        assert!(
            mixed.contains("external preset and overlay files"),
            "{mixed}"
        );
        assert!(mixed.contains("complete preset source tree"), "{mixed}");
        let hints: Vec<_> = mixed
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("shine preset lint "))
            .collect();
        assert_eq!(hints, ["shine preset lint <PATH> --format json"], "{mixed}");
    }
    assert!(!fixture.0.join("generator-ran").exists());
}

#[test]
fn verbose_update_reports_the_shared_surge_generator_once_before_inventory() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/app/surge");
    let dest = fixture.0.join("destination");
    fs::create_dir_all(preset.join("sub")).unwrap();
    let files = ["subscription-proxies.conf", "sub/wget-cloud-proxies.conf"];
    let mut metadata = format!(
        "metadata_schema_version = 2\ndest = {:?}\n",
        dest.to_str().unwrap()
    );
    metadata.push_str("[permissions]\nschema_version = 1\nnetwork = [{ scope = 'any' }]\n");
    for name in files.into_iter().chain(["local-rules.conf"]) {
        metadata.push_str(&format!("[[files]]\nsource = {name:?}\n"));
        fs::write(preset.join(name), "installed").unwrap();
    }
    fs::write(preset.join("shine.toml"), &metadata).unwrap();
    success(&fixture.run(&["app", "install", "surge", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    let script = "generate-subscription.ts";
    fs::write(
        preset.join(script),
        include_str!("../presets/app/surge/generate-subscription.ts"),
    )
    .unwrap();
    for (name, env) in files.iter().zip([
        "SURGE_SUBSCRIPTION_URL",
        "W_GET_CLOUD_SURGE_SUBSCRIPTION_URL",
    ]) {
        let entry = format!("source = {name:?}\n");
        metadata = metadata.replace(&entry, &format!("{entry}generator = {{ script = '{script}', runtime = 'bun', when_env = '{env}', env = [{{ source = '{env}', target = 'SURGE_SUBSCRIPTION_URL', sensitivity = 'secret' }}], auto = false }}\n"));
    }
    fs::write(preset.join("shine.toml"), metadata).unwrap();
    let overlay = fixture.0.join("overlay");
    fs::create_dir_all(overlay.join("app/surge")).unwrap();
    fs::write(overlay.join("app/surge").join(files[0]), "overlay data").unwrap();
    fs::write(fixture.0.join("state/config.toml"), format!(
        "schema_version = 3\npresets_overlay_dir = {:?}\n[env]\nSURGE_SUBSCRIPTION_URL = 'private-input'\nW_GET_CLOUD_SURGE_SUBSCRIPTION_URL = 'other-private-input'\n",
        overlay.to_str().unwrap()
    )).unwrap();
    // A local release-cache failure exercises the independent version warning offline.
    let cache = fixture.0.join("state/update-check.json");
    fs::remove_file(&cache).unwrap();
    fs::create_dir(&cache).unwrap();
    let run = |args: &[&str]| {
        // Combine stdout and stderr to check the order a terminal user sees.
        let log = fixture.0.join("terminal.log");
        let terminal = fs::File::create(&log).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_shine"));
        cmd.args(args)
            .stdout(terminal.try_clone().unwrap())
            .stderr(terminal);
        let output = fixture.run_command(cmd);
        let text = fs::read_to_string(log).unwrap();
        assert_eq!(output.status.code(), Some(1), "{text}");
        text
    };
    let text = run(&["update", "--run-generators", "--verbose"]);
    let mut rest = text.as_str();
    for expected in [
        "app/surge · 2 generated files could not be checked",
        "external preset and overlay files",
        "shine trust inspect app/surge",
        "Generator  generate-subscription.ts",
        "Static analysis · same report for these files · 0 blocking findings",
        "target determined at runtime",
        "calls outside verified coverage",
        "Dependency",
        "Declaration",
        "shine preset lint",
        "--format json",
        "App Configs",
        "2 generated files unchecked",
        "Shine version",
        "Check skipped",
        "Result",
        "2 files require generator trust",
    ] {
        rest = rest
            .split_once(expected)
            .unwrap_or_else(|| panic!("{expected}: {text}"))
            .1;
    }
    assert_eq!(text.matches("Static analysis").count(), 1);
    assert_eq!(
        text.matches("Generator  generate-subscription.ts").count(),
        1
    );
    for name in files {
        assert!(
            text.contains(name) || text.contains(&name.replace('/', "\\")),
            "{text}"
        );
    }
    for unwanted in [
        "note[",
        "configuration update check failed",
        "one or more App generators",
        "private-input",
    ] {
        assert!(!text.contains(unwanted), "{text}");
    }
    fs::write(preset.join("local-rules.conf"), "updated rules").unwrap();
    for verbose in [false, true] {
        let mut args = vec!["update", "surge", "--run-generators"];
        if verbose {
            args.push("--verbose");
        }
        let text = run(&args);
        assert!(
            text.contains("app/surge · 2 generated files could not be checked"),
            "{text}"
        );
        assert!(
            text.contains("external preset and overlay files")
                && text.contains("shine trust inspect app/surge"),
            "{text}"
        );
        for name in files {
            assert!(
                text.contains(name) || text.contains(&name.replace('/', "\\")),
                "{text}"
            );
        }
        for expected in [
            "Generator  generate-subscription.ts",
            "Static analysis",
            "calls outside verified coverage",
            "shine preset lint",
            "Result",
        ] {
            assert_eq!(
                text.matches(expected).count(),
                usize::from(verbose),
                "{expected}: {text}"
            );
        }
        let (report, diff) = text
            .split_once("--- Diff:")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(
            report.contains("shine trust inspect app/surge") && diff.contains("+updated rules"),
            "{text}"
        );
        assert!(
            !report.contains("Result") && diff.contains("Result") == verbose,
            "{text}"
        );
        for unwanted in [
            "note[",
            "one or more App generators",
            "No update available",
            "Shine version",
            "private-input",
        ] {
            assert!(!text.contains(unwanted), "{text}");
        }
    }
    assert_eq!(fixture.app_manifest_bytes(), receipt);
    for name in files {
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"installed");
    }
    assert!(!fixture.0.join("state/runtime/app").exists());
}

#[test]
fn compact_and_verbose_update_group_shared_generator_reports() {
    let fixture = Fixture::installed_app_with_generator();
    let metadata = fixture.0.join("state/presets/app/demo/shine.toml");
    let contents = fs::read_to_string(&metadata).unwrap()
        .replace("list_mode = 'files'", "list_mode = 'category'")
        .replace("source = 'config.txt'\n",
            "source = 'config.txt'\ngenerator = { script = 'generate.ts', runtime = 'bun', when_env = 'ENABLE', env = [{ source = 'ENABLE', sensitivity = 'plain' }], auto = true }\n");
    fs::write(&metadata, contents).unwrap();
    fs::write(fixture.0.join("state/presets/app/demo/generate.ts"),
        "import * as console from 'node:console'; unknownCall(); anotherUnknownCall(); await fetch(url);\n").unwrap();
    let skipped = fixture.run(&["update"]);
    success(&skipped);
    assert!(
        stdout(&skipped).contains("Skipped 2 generated files in app/demo."),
        "{skipped:?}"
    );
    assert!(!stdout(&skipped).to_lowercase().contains("trust"));
    let blocked = fixture.run(&["update", "--run-generators"]);
    assert_eq!(blocked.status.code(), Some(1), "{blocked:?}");
    let error = String::from_utf8_lossy(&blocked.stderr);
    assert_eq!(error.matches("Error:").count(), 1, "{blocked:?}");
    assert_eq!(
        error.matches("Generator  generate.ts").count(),
        1,
        "{blocked:?}"
    );
    for expected in [
        "Could not check 2 files",
        "config.txt",
        "manual.txt",
        "Static analysis could not verify a dependency, 2 calls, and a network target.",
        "shine trust inspect app/demo",
        "every listed generator, hook and artifact",
        "shine trust grant app/demo",
        "--verbose",
    ] {
        assert!(error.contains(expected), "{blocked:?}");
    }
    assert!(!error.contains("configuration update check failed"));
    let detailed = fixture.run(&["update", "--run-generators", "--verbose"]);
    assert_eq!(detailed.status.code(), Some(1));
    let detail = String::from_utf8_lossy(&detailed.stderr);
    assert_eq!(
        detail.matches("2 calls outside verified coverage").count(),
        1,
        "{detail}"
    );
    assert_eq!(
        detail.matches("Generator  generate.ts").count(),
        1,
        "{detail}"
    );
    assert!(!fixture.0.join("generator-ran").exists());
}

#[tokio::test]
async fn verbose_status_keeps_retired_sys_entries() {
    let fixture = Fixture::new();
    let os_id = cli::sys::detect_os_id().await.unwrap();
    let preset = fixture.0.join("state/presets/sys").join(&os_id);
    fs::create_dir_all(&preset).unwrap();
    let content = b"recorded content\n";
    let mut metadata = "version = 2\n".to_string();
    let mut remaining_metadata = metadata.clone();
    let mut receipt = "schema_version = 1\n".to_string();
    for (id, label) in [
        ("demo", "Demo system config"),
        ("other", "Other system config"),
    ] {
        let destination = fixture.0.join("home").join(format!("{id}.txt"));
        fs::write(&destination, content).unwrap();
        fs::write(preset.join(format!("{id}.txt")), content).unwrap();
        let item = format!(
            "[[items]]\nid = {id:?}\nlabel = {label:?}\nmode = 'managed'\ndriver = 'managed-file'\n[items.config]\nsource = '{id}.txt'\ntarget = {:?}\n",
            destination.to_str().unwrap()
        );
        metadata.push_str(&item);
        if id == "other" {
            remaining_metadata.push_str(&item);
        }
        receipt.push_str(&format!(
            "[[entries]]\nos_id = {os_id:?}\nitem_id = {id:?}\nlabel = {label:?}\nstatus = 'updated'\nupdated_at = '1'\nmanaged = true\n[entries.receipt]\ndriver = 'managed-file'\nversion = 1\ndestination = {:?}\ncontent_hash = {}\nprivileged = false\n", destination.to_str().unwrap(), shine_core::install::hash_content(content)
        ));
    }
    fs::write(fixture.0.join("state/sys-manifest.toml"), &receipt).unwrap();
    for (declarations, flag) in [(metadata, "--verbose"), (remaining_metadata, "--diff")] {
        fs::write(preset.join("shine.toml"), declarations).unwrap();
        let listed = fixture.run(&["list"]);
        success(&listed);
        assert!(
            stdout(&listed).lines().any(|line| line.trim() == "demo"),
            "{listed:?}"
        );
        let out = fixture.run(&["update", flag]);
        success(&out);
        assert!(!stdout(&out).contains("update available"), "{out:?}");
        assert_eq!(
            fs::read_to_string(fixture.0.join("state/sys-manifest.toml")).unwrap(),
            receipt
        );
    }
}

#[test]
fn app_info_places_status_before_paths_and_full_destinations_after_descriptions() {
    let fixture = Fixture::new();
    let preset = fixture.0.join("state/presets/app/demo");
    for directory in ["rules", "themes", "launch"] {
        fs::create_dir_all(preset.join(directory)).unwrap();
    }
    fs::write(
        preset.join("shine.toml"),
        r#"
dest = '$HOME/.config/example-app'
[[files]]
source = 'config.toml'
description = 'Main application settings.'
[[files]]
source = 'rules/lan.list'
[[files]]
source = 'themes/old.toml'
target = 'themes/dark.toml'
description = 'Dark theme settings.'
[[files]]
source = 'launch/example.plist'
dest = '~/.config/example-app-extra/LaunchAgents'
target = 'example.plist'
description = 'Launch agent configuration.'
"#,
    )
    .unwrap();
    for path in [
        "config.toml",
        "rules/lan.list",
        "themes/old.toml",
        "launch/example.plist",
    ] {
        fs::write(preset.join(path), "example\n").unwrap();
    }
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    fs::remove_file(
        fixture
            .0
            .join("home/.config/example-app-extra/LaunchAgents/example.plist"),
    )
    .unwrap();
    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(
        text.contains(concat!(
            "  Destination  ~/.config/example-app\n",
            "  Files        4\n\n",
            "  ✓  config.toml  [up to date]\n",
            "       Main application settings.\n",
            "  ✓  rules/lan.list  [up to date]\n",
            "  ✓  themes/old.toml  [up to date]  → themes/dark.toml\n",
            "       Dark theme settings.\n",
            "  !  launch/example.plist  [missing on disk]\n",
            "       Launch agent configuration.\n",
            "       → ~/.config/example-app-extra/LaunchAgents/example.plist\n",
        )),
        "{text}"
    );

    let legacy = fixture.0.join("state/presets/app/legacy");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(
        legacy.join("settings"),
        "# shine-dest: ~/.config/legacy-settings\n",
    )
    .unwrap();
    fs::write(legacy.join("startup"), "startup settings\n").unwrap();
    let text = fixture.run_stdout(&["app", "info", "legacy"]);
    assert!(!text.contains("Destination"), "{text}");
    assert!(
        text.contains(concat!(
            "  ✗  settings  [not installed]\n",
            "       shine-dest: ~/.config/legacy-settings\n",
            "       → ~/.config/legacy-settings\n",
        )),
        "{text}"
    );
    assert!(
        text.contains("  ✗  startup  [not installed]\n       → ~/.config/legacy/startup\n"),
        "{text}"
    );
}

#[test]
fn app_info_summarizes_observed_states_and_only_suggests_applicable_actions() {
    let fixture = Fixture::new();
    fixture.app(false);
    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(
        text.ends_with("  2 not installed\n  Run `shine install app/demo` to install.\n"),
        "{text}"
    );

    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(text.ends_with("  2 up to date\n"), "{text}");

    fixture.app(true);
    let output = fixture.run(&["app", "info", "demo"]);
    success(&output);
    let text = stdout(&output);
    assert!(
        text.contains("  !  manual.txt  [generator not evaluated]\n"),
        "{text}"
    );
    assert!(
        text.ends_with(concat!(
            "  1 up to date · 1 generator not evaluated\n",
            "  Run generators to check output with `shine app info demo --run-generators`.\n",
        )),
        "{text}"
    );

    fs::remove_file(fixture.0.join("destination/manual.txt")).unwrap();
    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(
        text.contains("  !  manual.txt  [missing on disk]\n"),
        "{text}"
    );
    assert!(
        text.contains("  1 up to date · 1 generator not evaluated · 1 missing on disk\n"),
        "{text}"
    );
    assert!(
        text.ends_with(
            "  Run `shine install app/demo` to restore missing files or managed keys.\n"
        ),
        "{text}"
    );
    assert!(!fixture.0.join("generator-ran").exists());
    assert_eq!(fixture.app_manifest_bytes(), receipt);
}

#[test]
fn app_info_reports_stale_destination_ownership_before_suggesting_replacement() {
    let fixture = Fixture::new();
    fixture.app(false);
    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let preset = fixture.0.join("state/presets/app/demo");
    let metadata = preset.join("shine.toml");
    fs::write(
        &metadata,
        fs::read_to_string(&metadata).unwrap().replace(
            "source = 'manual.txt'",
            "source = 'renamed.txt'\ntarget = 'manual.txt'",
        ),
    )
    .unwrap();
    fs::rename(preset.join("manual.txt"), preset.join("renamed.txt")).unwrap();
    let edited = fixture.0.join("destination/config.txt");
    fs::write(&edited, "local edit\n").unwrap();
    let receipt = fixture.0.join("state/app-manifest.toml");
    let before = fs::read(&receipt).unwrap();

    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(
        text.contains("  !  renamed.txt  [destination occupied]  → manual.txt\n"),
        "{text}"
    );
    assert!(
        text.contains("  1 user modified · 1 destination occupied\n"),
        "{text}"
    );
    assert!(!text.contains("shine install"), "{text}");
    assert_eq!(fs::read(&receipt).unwrap(), before);
    assert_eq!(fs::read_to_string(&edited).unwrap(), "local edit\n");
}

#[test]
fn app_list_shares_category_summaries_and_preserves_installed_views() {
    let fixture = Fixture::new();
    fixture.app(false);
    let metadata = fixture.0.join("state/presets/app/demo/shine.toml");
    let original = fs::read_to_string(&metadata).unwrap();
    let first_line = "設定".repeat(20);
    let description = format!("{first_line} Continuation text.");
    fs::write(
        &metadata,
        format!("description = {description:?}\n{original}"),
    )
    .unwrap();
    let solo = fixture.0.join("state/presets/app/solo");
    fs::create_dir_all(&solo).unwrap();
    fs::write(solo.join("settings.txt"), "# Standalone settings.\n").unwrap();

    let text = fixture.run_stdout(&["app", "list"]);
    assert!(text.starts_with("◈ Preset Source"), "{text}");
    assert!(!text.contains("Shell Deployment"), "{text}");
    assert!(
        text.ends_with(&format!(
            "App Preset Categories\n\n  demo  {first_line}\n        Continuation text.\n  solo  Standalone settings.\n\n\
             View files and status with `shine app info <CATEGORY>`.\n\
             Preview installation with `shine app install <CATEGORY> --dry-run`.\n"
        )),
        "{text}"
    );

    let output = fixture.run(&["list", "--available", "app"]);
    success(&output);
    assert_eq!(stdout(&output), text);

    let text = fixture.run_stdout(&["app", "info", "demo"]);
    assert!(text.contains("  Files        2\n"), "{text}");
    assert!(
        text.contains("  ✗  config.txt  [not installed]\n"),
        "{text}"
    );
    assert!(!fixture.0.join("state/app-manifest.toml").exists());
    assert!(!fixture.0.join("destination").exists());

    success(&fixture.run(&["app", "install", "demo", "--yes"]));
    let text = fixture.run_stdout(&["list"]);
    assert!(text.ends_with("==> App Configs\ndemo\n"), "{text}");

    let text = fixture.run_stdout(&["update", "--verbose", "--diff"]);
    for label in ["demo/config.txt", "demo/manual.txt"] {
        assert!(text.contains(label), "{text}");
    }
}

async fn overview_sys_manifest(root: PathBuf) -> PathBuf {
    let os = cli::sys::detect_os_id().await.unwrap();
    let provider = match os.as_str() {
        "windows" => "winget",
        "arch" => "pacman",
        "ubuntu" => "apt",
        _ => "homebrew",
    };
    let sys = root.join("sys").join(os);
    fs::create_dir_all(&sys).unwrap();
    let path = sys.join("shine.toml");
    fs::write(
        &path,
        format!(
            r#"version = 2
description = 'sys-before'
[[items]]
id = 'example'
label = 'Example system item'
detect = {{ kind = 'path', path = '~/.present' }}
install = {{ kind = 'package', provider = '{provider}', package = 'example' }}
"#
        ),
    )
    .unwrap();
    path
}

#[tokio::test]
async fn available_overview_prints_one_source_header_and_reuses_scoped_catalogs() {
    let fixture = Fixture::new();
    fixture.app(false);
    let state = fixture.0.join("state");
    fs::create_dir(state.join("overlay")).unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version = 3\npresets_overlay_dir = 'overlay'\n",
    )
    .unwrap();
    let shell = state.join("presets/shell/demo");
    fs::create_dir(&shell).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    fs::write(shell.join(script), "# Shell command summary.\n").unwrap();

    let sys_manifest = overview_sys_manifest(state.join("presets")).await;

    let run = |args: &[&str]| {
        let output = fixture.run(args);
        success(&output);
        stdout(&output)
    };
    let shell = run(&["shell", "list"]);
    assert!(
        shell.contains("    tool    Shell command summary.\n"),
        "{shell}"
    );
    let app = run(&["app", "list"]);
    let (_, app_body) = app.split_once("\n\n").unwrap();
    let sys = run(&["sys", "list"]);
    let (_, sys_body) = sys.split_once("\n\n").unwrap();
    assert!(sys_body.contains("example"), "{sys_body}");
    assert_eq!(run(&["list", "--available", "sys"]), sys);

    let overview = run(&["list", "--available"]);
    for note in ["◈ Preset Source", "◈ Presets Overlay", "◈ Shell Deployment"] {
        assert_eq!(overview.matches(note).count(), 1, "{overview}");
    }
    assert_eq!(overview, format!("{shell}\n{app_body}\n{sys_body}"));

    fs::write(sys_manifest, "[invalid").unwrap();
    let failed = fixture.run(&["list", "--available"]);
    assert!(!failed.status.success());
    assert_eq!(stdout(&failed), format!("{shell}\n{app_body}\n"));
}

#[tokio::test]
async fn available_overview_keeps_its_snapshot_when_sources_change_between_sections() {
    use std::io::{BufRead, BufReader, Read};

    let fixture = Fixture::new();
    let state = fixture.0.join("state");
    fs::write(
        state.join("config.toml"),
        "schema_version = 3\npresets_overlay_dir = 'overlay'\n",
    )
    .unwrap();
    let shell = state.join("presets/shell/demo");
    fs::create_dir_all(&shell).unwrap();
    let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
    // Keep Shell writing to the pipe until the parent has changed both later sections.
    fs::write(
        shell.join(script),
        format!("# {}\n", "x".repeat(2 * 1024 * 1024)),
    )
    .unwrap();
    let app = state.join("presets/app/before");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("file.txt"), "config").unwrap();
    let manifest = overview_sys_manifest(state.join("overlay")).await;
    let before = fs::read_to_string(&manifest).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
    let mut child = fixture
        .configure_command(&mut command)
        .args(["list", "--available"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim_end() != "Shell Preset Categories" {
        line.clear();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "missing Shell section"
        );
    }
    fs::rename(&app, app.with_file_name("after")).unwrap();
    fs::write(&manifest, before.replace("sys-before", "sys-after")).unwrap();
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("  before\n") && rest.contains("sys-before") && rest.contains("example"));
    let text = fixture.run_stdout(&["list", "--available"]);
    assert!(text.contains("  after\n") && text.contains("sys-after") && text.contains("example"));
}

fn assert_update_columns(fixture: &Fixture, verbose_diff_marker: &str) {
    for (args, marker) in [
        (&["update", "--diff"][..], "update available"),
        (&["update", "--verbose"][..], "update available"),
        (&["update", "--verbose", "--diff"][..], verbose_diff_marker),
    ] {
        let text = fixture.run_stdout(args);
        let widths: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("  ↑  "))
            .map(|line| console::measure_text_width(line.split_once(marker).unwrap().0))
            .collect();
        assert_eq!(widths.len(), 3, "{text}");
        assert!(widths.iter().all(|width| *width == widths[0]), "{text}");
    }
}

#[test]
fn app_catalog_and_update_columns_use_unicode_display_width() {
    let fixture = Fixture::new();
    for category in ["abc", "猫", "e\u{301}"] {
        let preset = fixture.0.join("state/presets/app").join(category);
        fs::create_dir_all(&preset).unwrap();
        let destination = fixture.0.join("destination").join(category);
        let mut metadata = format!(
            "metadata_schema_version = 2\ndescription = 'Catalog description'\ndest = {}\n",
            serde_json::to_string(destination.to_str().unwrap()).unwrap()
        );
        for source in ["abc.txt", "猫.txt", "e\u{301}.txt"] {
            metadata.push_str(&format!(
                "[[files]]\nsource = {}\n",
                serde_json::to_string(source).unwrap()
            ));
            fs::write(preset.join(source), "original\n").unwrap();
        }
        fs::write(preset.join("shine.toml"), metadata).unwrap();
    }
    let text = fixture.run_stdout(&["app", "list"]);
    let widths: Vec<_> = text
        .lines()
        .filter_map(|line| {
            line.split_once("Catalog description")
                .map(|(prefix, _)| console::measure_text_width(prefix))
        })
        .collect();
    assert_eq!(widths.len(), 3, "{text}");
    assert!(widths.iter().all(|width| *width == widths[0]), "{text}");
    let text = fixture.run_stdout(&["app", "info", "abc"]);
    for source in ["abc.txt", "猫.txt", "e\u{301}.txt"] {
        assert!(
            text.contains(&format!("  ✗  {source}  [not installed]\n")),
            "{text}"
        );
    }

    success(&fixture.run(&["app", "install", "--yes"]));
    let receipt = fixture.app_manifest_bytes();
    for category in ["abc", "猫", "e\u{301}"] {
        fs::write(
            fixture
                .0
                .join("state/presets/app")
                .join(category)
                .join("abc.txt"),
            "updated\n",
        )
        .unwrap();
    }
    assert_update_columns(&fixture, "→");
    assert_eq!(fixture.app_manifest_bytes(), receipt);
}

#[test]
fn shell_update_columns_use_unicode_display_width_without_changing_receipts() {
    let fixture = Fixture::new();
    for category in ["abc", "猫", "e\u{301}"] {
        let preset = fixture.0.join("state/presets/shell").join(category);
        fs::create_dir_all(&preset).unwrap();
        fs::write(preset.join("shine.toml"), format!(
            "[[files]]\nsource = 'run.ts'\ntarget = {}\nruntime = 'bun'\n[files.permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n", serde_json::to_string(category).unwrap()
        )).unwrap();
        fs::write(preset.join("run.ts"), "console.log('original');\n").unwrap();
        let target = format!("{category}/{category}");
        success(&fixture.run(&["trust", "grant", &format!("shell/{target}"), "--yes"]));
        success(&fixture.run(&["shell", "install", &target, "--yes"]));
        fs::write(preset.join("run.ts"), "console.log('changed');\n").unwrap();
    }
    let receipt = fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap();
    assert_update_columns(&fixture, "update available");
    assert_eq!(
        fs::read(fixture.0.join("state/shell-manifest.toml")).unwrap(),
        receipt
    );
}

#[test]
fn code_analysis_blocks_supported_scripts_before_execution_in_every_cli_evaluation() {
    for code in [
        "fetch('https://private.example/SECRET_LITERAL');",
        "const broken = ;",
        "localCall(); localCall(); localCall(); localCall(); fetch('https://private.example/SECRET_LITERAL'); fetch('https://private.example/SECRET_LITERAL');",
    ] {
        let fixture = Fixture::installed_app_with_generator();
        let preset = fixture.0.join("state/presets/app/demo");
        fs::write(preset.join("generate.ts"), code).unwrap();
        success(&fixture.run(&["trust", "grant", "app/demo", "--yes"]));
        let receipt = fixture.app_manifest_bytes();
        let content = fs::read(fixture.0.join("destination/manual.txt")).unwrap();
        let ordinary = fixture.run(&["app", "info", "demo"]);
        success(&ordinary);
        assert!(!stdout(&ordinary).contains("code_analysis_"));
        for args in [
            vec!["app", "info", "demo", "--run-generators"],
            vec!["info", "app/demo", "--run-generators"],
            vec!["info", "app/demo", "--run-generators", "--verbose"],
            vec!["info", "app/demo", "--run-generators", "--diff"],
            vec!["update", "app/demo", "--run-generators"],
            vec!["update", "app/demo", "--run-generators", "--verbose"],
            vec!["update", "--run-generators"],
            vec!["update", "--run-generators", "--verbose"],
            vec!["update", "--run-generators", "--diff"],
            vec!["app", "install", "demo", "--replace-managed", "--yes"],
            vec![
                "app",
                "install",
                "demo",
                "--replace-managed",
                "--yes",
                "--verbose",
            ],
        ] {
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
            let text = format!(
                "{}{}",
                stdout(&output),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(text.contains("code_analysis_"), "{args:?}: {text}");
            if code.contains("localCall") {
                let detailed = args.contains(&"--verbose")
                    || args.contains(&"--diff")
                    || args.starts_with(&["app", "info"]);
                assert_eq!(
                    text.contains("4 diagnostics (code)"),
                    !detailed,
                    "{args:?}: {text}"
                );
                assert_eq!(
                    text.matches("note[code_analysis_call_unknown]").count(),
                    if detailed { 4 } else { 1 },
                    "{args:?}: {text}"
                );
                assert_eq!(
                    text.matches("error[code_analysis_declaration_difference]")
                        .count(),
                    2,
                    "{args:?}: {text}"
                );
                assert!(text.contains("behavior static analysis could not verify"));
                assert!(!text.contains("existing code trust is still required"));
            }
            assert!(!text.contains("SECRET_LITERAL"));
            assert!(!text.contains("private.example"));
            assert!(!fixture.0.join("state/runtime/app").exists());
            assert_eq!(fixture.app_manifest_bytes(), receipt);
            assert_eq!(
                fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
                content
            );
        }
    }
}

#[test]
fn code_analysis_details_do_not_grant_trust_for_advisory_only_code() {
    let fixture = Fixture::installed_app_with_generator();
    fs::write(
        fixture.0.join("state/presets/app/demo/generate.ts"),
        "function localCall() {} localCall(); localCall(); localCall(); localCall();",
    )
    .unwrap();
    let receipt = fixture.app_manifest_bytes();
    let content = fs::read(fixture.0.join("destination/manual.txt")).unwrap();
    for base in [
        vec!["info", "app/demo", "--run-generators"],
        vec!["update", "--run-generators"],
        vec!["app", "install", "demo", "--replace-managed", "--yes"],
    ] {
        for verbose in [false, true] {
            let mut args = base.clone();
            if verbose {
                args.push("--verbose");
            }
            let output = fixture.run(&args);
            let text = format!(
                "{}{}",
                stdout(&output),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.status.code(), Some(1), "{args:?}: {text}");
            if args == ["update", "--run-generators"] {
                assert!(
                    text.contains("Static analysis could not verify 4 calls."),
                    "{text}"
                );
                assert!(!text.contains("note[code_analysis_call_unknown]"), "{text}");
            } else if args == ["update", "--run-generators", "--verbose"] {
                assert!(
                    text.contains("4 calls outside verified coverage") && text.contains("Calls"),
                    "{text}"
                );
                assert!(!text.contains("note[code_analysis_call_unknown]"), "{text}");
            } else {
                assert_eq!(
                    text.matches("note[code_analysis_call_unknown]").count(),
                    if verbose { 4 } else { 1 },
                    "{args:?}: {text}"
                );
            }
            assert!(!text.contains("error[code_analysis_"), "{args:?}: {text}");
            assert!(text.contains("trust"), "{args:?}: {text}");
            assert!(!fixture.0.join("state/runtime/app").exists());
            assert_eq!(fixture.app_manifest_bytes(), receipt);
            assert_eq!(
                fs::read(fixture.0.join("destination/manual.txt")).unwrap(),
                content
            );
        }
    }
}
