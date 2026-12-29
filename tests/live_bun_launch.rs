//! Real launcher tests using an isolated installation and a locally compiled Bun probe.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::LazyLock,
};

const PROBE: &str = r#"
use std::{env, fs, io::Write, process::Command};
fn main() {
    if env::current_exe().unwrap().file_stem().unwrap() == "shine" {
        let mut log = fs::OpenOptions::new().append(true).create(true).open(env::var_os("PROBE_SHINE_LOG").unwrap()).unwrap();
        writeln!(log, "shine").unwrap();
        let status = Command::new(env::var_os("PROBE_REAL_SHINE").unwrap()).args(env::args_os().skip(1)).status().unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    if env::current_exe().unwrap().file_stem().unwrap() == "gpg" {
        assert_eq!(env::args().nth(1).as_deref(),Some("--decrypt"));
        let dir = std::path::PathBuf::from(env::var_os("PROBE_GATE").unwrap());
        fs::OpenOptions::new().write(true).create_new(true).open(dir.join("waiting")).unwrap();
        let start=std::time::Instant::now();
        while !dir.join("release").exists() {
            assert!(start.elapsed().as_secs() < 30);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        print!("project-a");
        if env::var_os("PROBE_FAIL").is_some(){std::process::exit(1);}
        return;
    }
    if env::current_exe().unwrap().file_stem().unwrap() == "age" {
        let args:Vec<_>=env::args_os().skip(1).collect();
        if args[0]=="--version" { println!("1.3.0"); return; }
        assert_eq!(args.len(),4);
        assert_eq!(args[0],"-d");
        assert_eq!(args[1],"-i");
        assert_eq!(args[2],env::var_os("PROBE_IDENTITY").unwrap());
        assert_eq!(fs::read(&args[2]).unwrap(),b"runtime");
        assert_eq!(fs::read(&args[3]).unwrap(),b"project");
        print!("decrypted");
        return;
    }
    if let Some(marker) = env::var_os("PROBE_BUN_STARTED") { fs::write(marker, b"started").unwrap(); }
    if env::var_os("PROBE_NESTED").is_some() {
        // The same nested invocation used by ccenv for a plaintext lookup.
        let result = Command::new("shine").args(["env","get","TOKEN"]).output().unwrap();
        assert!(result.status.success(),"{result:?}");
        println!("nested={}",String::from_utf8(result.stdout).unwrap().trim());
    }
    if env::var_os("PROBE_ROOT").is_some() {
        println!("root={}",env::var("SHINE_CONFIG_DIR").unwrap_or_default());
        eprintln!("probe stderr");
    }
    println!("token={}", env::var("ALIAS").unwrap_or_default());
    println!("inherited={}", env::var("INHERITED").unwrap_or_default());
    println!("undeclared={}", env::var("UNDECLARED").unwrap_or_default());
    println!("cwd={}", env::current_dir().unwrap().display());
    let args: Vec<_> = env::args_os().skip(1).collect();
    println!("mode={}", args[0].to_string_lossy());
    println!("script={}", fs::read_to_string(&args[1]).unwrap().trim());
    for arg in &args[2..] {
        #[cfg(unix)] let bytes = { use std::os::unix::ffi::OsStrExt; arg.as_bytes().to_vec() };
        #[cfg(windows)] let bytes = arg.to_string_lossy().as_bytes().to_vec();
        println!("arg={}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    }
    if env::var("PROBE_READ_STDIN").is_ok() {
        if let Some(ready) = env::var_os("PROBE_STDIN_READY") { fs::write(ready, "ready").unwrap(); }
        let mut input = String::new(); std::io::stdin().read_line(&mut input).unwrap(); println!("input={}", input.trim());
    }
    if let Some(ready) = env::var_os("PROBE_READY") {
        let pending = std::path::PathBuf::from(&ready).with_extension("pending");
        fs::write(&pending, std::process::id().to_string()).unwrap();
        fs::rename(pending, ready).unwrap();
        loop { std::thread::sleep(std::time::Duration::from_secs(1)); }
    }
    #[cfg(unix)] if env::var("PROBE_SIGNAL").is_ok() {
        Command::new("/bin/kill").args(["-TERM", &std::process::id().to_string()]).status().unwrap();
    }
    std::process::exit(env::var("PROBE_EXIT").unwrap_or_else(|_| "0".into()).parse().unwrap());
}
"#;

struct Probe(PathBuf);
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
static PROBE_BINARY: LazyLock<Probe> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("shine-live-bun-probe-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("probe.rs"), PROBE).unwrap();
    let output = Command::new("rustc")
        .arg("--edition=2024")
        .arg(dir.join("probe.rs"))
        .arg("-o")
        .arg(dir.join(executable("probe")))
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    Probe(dir)
});

fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
struct Fixture {
    root: PathBuf,
    state: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new(env: bool) -> Self {
        Self::with_root(env, |_, state| state)
    }
    fn with_root(env: bool, select: impl FnOnce(&Path, PathBuf) -> PathBuf) -> Self {
        Self::with_paths(env, select, None)
    }
    fn with_paths(
        env: bool,
        select: impl FnOnce(&Path, PathBuf) -> PathBuf,
        presets: Option<&str>,
    ) -> Self {
        let fixture = Self::uninstalled(env, select);
        for args in [
            &["trust", "grant", "shell/demo/run", "--development", "--yes"][..],
            &["install", "shell/demo/run", "--yes"],
        ] {
            let mut command = fixture.shine();
            if let Some(path) = presets {
                command
                    .env("SHINE_PRESETS", path)
                    .current_dir(fixture.root.join("project"));
            }
            fixture.assert_ok(command.args(args).output().unwrap());
        }
        fixture
    }
    fn uninstalled(env: bool, select: impl FnOnce(&Path, PathBuf) -> PathBuf) -> Self {
        let root = std::env::temp_dir().join(format!("shine-live-bun-{}", uuid::Uuid::new_v4()));
        // This is a nondefault directory named .shine, with literal shell syntax in its parent.
        let state = root
            .join("state 'quotes' $literal `literal` %PROBE_EXPAND% !literal! &")
            .join(".shine");
        for dir in [
            state.clone(),
            root.join("tools"),
            root.join("other"),
            root.join("project"),
            root.join("home/AppData/Roaming"),
            root.join("home/AppData/Local"),
            state.join("presets/shell/demo"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        let config = "schema_version = 2\nexternal_shell_mode = 'live'\n[env]\nTOKEN = 'installed'\nUNDECLARED = 'must-not-inject'\nVALUE = 'installed-template'\n";
        fs::write(state.join("config.toml"), config).unwrap();
        // Trust and installation must not wait for a release lookup before the launch probe.
        let cache = serde_json::json!({
            "latest_version": "2.14.2",
            "checked_at_unix_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
        });
        fs::write(state.join("update-check.json"), cache.to_string()).unwrap();
        fs::write(
            root.join("other/config.toml"),
            config.replace("installed", "wrong-store"),
        )
        .unwrap();
        fs::write(
            root.join("project/shine.config.toml"),
            "[env]\nTOKEN = 'project'\nVALUE = 'project-template'\n",
        )
        .unwrap();
        fs::write(
            root.join("project/shine.env.toml"),
            "TOKEN = 'override'\nVALUE = 'override-template'\n",
        )
        .unwrap();
        fs::write(
            root.join("project/shine.workspace.toml"),
            "invalid workspace deliberately ignored",
        )
        .unwrap();
        fs::write(state.join("presets/shell/demo/run.ts"), "@@VALUE@@\n").unwrap();
        fs::write(state.join("presets/shell/demo/shine.toml"), format!("[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\nenvironment = [{{ name = 'TOKEN', sensitivity = 'plain' }}, {{ name = 'VALUE', sensitivity = 'plain' }}]\n[[files]]\nsource = 'run.ts'\ntarget = 'run'\nruntime = 'bun'\ntransforms = ['template']\nenv = {}\n", if env { "[{ source = 'TOKEN', target = 'ALIAS', sensitivity = 'plain' }]" } else { "[]" })).unwrap();
        for name in ["bun", "shine"] {
            fs::copy(
                PROBE_BINARY.0.join(executable("probe")),
                root.join("tools").join(executable(name)),
            )
            .unwrap();
        }
        let state = select(&root, state);
        Self { root, state }
    }
    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        // Keep OS runtime variables (SystemRoot on Windows) while overriding all Shine roots.
        command
            .env("SHINE_CONFIG_DIR", self.root.join("other"))
            .env_remove("SHINE_PRESETS")
            .env("HOME", self.root.join("home"))
            .env("USERPROFILE", self.root.join("home"))
            .env("APPDATA", self.root.join("home/AppData/Roaming"))
            .env("LOCALAPPDATA", self.root.join("home/AppData/Local"))
            .env("PROBE_EXPAND", "incorrect-expanded-path")
            .env("PROBE_REAL_SHINE", env!("CARGO_BIN_EXE_shine"))
            .env("PROBE_SHINE_LOG", self.root.join("shine.log"))
            // Only the individual test may enable probe writes, waits or overrides.
            .env_remove("PROBE_BUN_STARTED")
            .env_remove("PROBE_READY")
            .env_remove("PROBE_READ_STDIN")
            .env_remove("PROBE_STDIN_READY")
            .env_remove("PROBE_SIGNAL")
            .env_remove("PROBE_EXIT")
            .env_remove("PROBE_NESTED")
            .env_remove("PROBE_ROOT")
            .env_remove("PROBE_GATE")
            .env_remove("PROBE_FAIL")
            .env_remove("PROBE_IDENTITY")
            .env("INHERITED", "retained")
            .env_remove("UNDECLARED")
            .env("ALIAS", "inherited-wrong")
            .env(
                "PATH",
                std::env::join_paths(std::iter::once(self.root.join("tools")).chain(
                    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
                ))
                .unwrap(),
            )
            .current_dir(self.root.join("project"))
            .stdin(Stdio::null());
        command
    }
    fn shine(&self) -> Command {
        let mut command = self.command(Path::new(env!("CARGO_BIN_EXE_shine")));
        command
            .arg("--config-dir")
            .arg(&self.state)
            .current_dir(&self.root);
        command
    }
    fn launcher(&self) -> Command {
        self.named_launcher("run")
    }
    fn named_launcher(&self, name: &str) -> Command {
        #[cfg(unix)]
        {
            self.command(&self.state.join("bin").join(name))
        }
        #[cfg(windows)]
        {
            let mut command = self.command(Path::new("cmd.exe"));
            let entry = self.root.join("entry.cmd");
            fs::copy(self.state.join("bin").join(format!("{name}.cmd")), &entry).unwrap();
            command.args(["/D", "/V:ON", "/C"]).arg(entry);
            command
        }
    }
    fn launch_ok(&self) -> String {
        self.assert_ok(self.launcher().output().unwrap())
    }
    fn launch_failure(&self) -> Output {
        let output = self.launcher().output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        output
    }
    fn assert_ok(&self, output: Output) -> String {
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn live_bun_launcher_binds_state_keeps_project_layers_and_argv() {
    let fixture = Fixture::new(true);
    let output = fixture.assert_ok(
        fixture
            .launcher()
            .args(["", "--config-dir", "--", "中文 value", "--flag"])
            .output()
            .unwrap(),
    );
    assert!(output.contains("token=override"), "{output}");
    assert!(output.contains("script=installed-template"), "{output}");
    assert!(output.contains("inherited=retained"));
    assert!(output.contains("undeclared=\n") || output.contains("undeclared=\r\n"));
    assert!(output.contains("arg=\n") || output.contains("arg=\r\n"));
    assert!(output.contains("arg=2d2d636f6e6669672d646972"));
    assert_eq!(
        fs::read_to_string(fixture.root.join("shine.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let rendered = fixture.state.join("rendered/shell/demo/run.ts");
    let before = fs::metadata(&rendered).unwrap().modified().unwrap();
    fixture.launch_ok();
    assert_eq!(fs::metadata(&rendered).unwrap().modified().unwrap(), before);
    fs::write(
        fixture.state.join("presets/shell/demo/run.ts"),
        "changed @@VALUE@@\n",
    )
    .unwrap();
    let output = fixture.launch_ok();
    assert!(output.contains("script=changed installed-template"));
    // Metadata cannot silently expand the installed env declaration or change the runtime.
    fs::write(
        fixture.state.join("presets/shell/demo/shine.toml"),
        "invalid changed metadata",
    )
    .unwrap();
    assert!(fixture.launch_ok().contains("token=override"));
}

#[test]
fn live_bun_renders_user_env_and_injects_project_env() {
    let fixture = Fixture::new(true);
    fs::remove_file(fixture.root.join("project/shine.env.toml")).unwrap();
    fs::write(
        fixture.state.join("shine.env.toml"),
        "TOKEN = 'global-sidecar'\nVALUE = 'global-sidecar-template'\n",
    )
    .unwrap();
    let output = fixture.launch_ok();
    assert!(output.contains("token=project"), "{output}");
    assert!(
        output.contains("script=global-sidecar-template"),
        "{output}"
    );
    fs::write(fixture.root.join("project/shine.config.toml"), "").unwrap();
    let output = fixture.launch_ok();
    assert!(output.contains("token=global-sidecar"), "{output}");
    assert!(
        output.contains("script=global-sidecar-template"),
        "{output}"
    );
}

#[test]
fn live_bun_probe_controls_are_opt_in() {
    let dir =
        Probe(std::env::temp_dir().join(format!("shine-bun-parent-{}", uuid::Uuid::new_v4())));
    fs::create_dir(&dir.0).unwrap();
    let started = dir.0.join("started");
    let stdin = dir.0.join("stdin");
    let ready = dir.0.join("ready");
    fs::write(&started, "untouched").unwrap();
    // A leaked PROBE_READY must fail the rename before the probe's infinite wait.
    fs::create_dir(&ready).unwrap();
    let case = "live_bun_empty_env_exit_codes_and_errors";
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", case, "--nocapture"])
        .env("PROBE_BUN_STARTED", &started)
        .env("PROBE_READ_STDIN", "1")
        .env("PROBE_STDIN_READY", &stdin)
        .env("PROBE_READY", &ready)
        .env("PROBE_EXIT", "73")
        .output()
        .unwrap();
    assert_eq!(
        (
            fs::read_to_string(&started).unwrap(),
            stdin.exists(),
            ready.with_extension("pending").exists()
        ),
        ("untouched".into(), false, false)
    );
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains(case),
        "{out:?}"
    );
}

#[test]
fn live_bun_empty_env_exit_codes_and_errors() {
    let fixture = Fixture::new(false);
    fs::write(fixture.root.join("project/shine.config.toml"), "broken=[").unwrap();
    let output = fixture.launch_ok();
    assert!(output.contains("token=inherited-wrong"));
    assert!(output.contains("script=installed-template"));
    assert_eq!(
        fixture
            .launcher()
            .env("PROBE_EXIT", "42")
            .output()
            .unwrap()
            .status
            .code(),
        Some(42)
    );
    let rendered = fixture.state.join("rendered/shell/demo/run.ts");
    let last_good = fs::read(&rendered).unwrap();
    fs::write(
        fixture.state.join("presets/shell/demo/run.ts"),
        "@@MISSING@@",
    )
    .unwrap();
    fixture.launch_failure();
    assert_eq!(fs::read(&rendered).unwrap(), last_good);
    fs::write(
        fixture.state.join("shell-operation-journal.toml"),
        "corrupt journal",
    )
    .unwrap();
    assert!(!fixture.launcher().output().unwrap().status.success());
    assert!(
        fixture
            .shine()
            .args(["__shell-launch", "shell/demo/run"])
            .output()
            .unwrap()
            .status
            .code()
            .is_some_and(|code| code != 0)
    );
}

#[cfg(unix)]
#[test]
fn live_bun_preserves_non_utf8_arguments_and_signal_exit_mapping() {
    use std::os::unix::ffi::OsStringExt;
    let fixture = Fixture::new(true);
    let output = fixture.assert_ok(
        fixture
            .launcher()
            .arg(std::ffi::OsString::from_vec(vec![0xff, b'x']))
            .output()
            .unwrap(),
    );
    assert!(output.contains("arg=ff78"));
    assert_eq!(
        fixture
            .launcher()
            .env("PROBE_SIGNAL", "1")
            .output()
            .unwrap()
            .status
            .code(),
        Some(143)
    );
}

#[test]
fn live_bun_missing_env_and_corrupt_secret_do_not_execute_or_leak() {
    let fixture = Fixture::new(true);
    fs::write(
        fixture.root.join("project/shine.env.toml"),
        "VALUE = 'latest-template'\nTOKEN_SECRET = 'age:DO_NOT_LOG_THIS_CIPHERTEXT'\n",
    )
    .unwrap();
    fs::write(
        fixture.state.join("shine.env.toml"),
        "VALUE='latest-user-template'",
    )
    .unwrap();
    let output = fixture.launch_failure();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("DO_NOT_LOG_THIS_CIPHERTEXT"));
    assert_eq!(
        fs::read_to_string(fixture.state.join("rendered/shell/demo/run.ts")).unwrap(),
        "latest-user-template\n"
    );
    fs::write(
        fixture.root.join("project/shine.env.toml"),
        "VALUE = 'latest-template'\n",
    )
    .unwrap();
    for path in [
        fixture.state.join("config.toml"),
        fixture.root.join("project/shine.config.toml"),
    ] {
        let content = fs::read_to_string(&path).unwrap();
        fs::write(
            path,
            content
                .lines()
                .filter(|line| !line.starts_with("TOKEN ="))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
    }
    fixture.launch_failure();
}

#[cfg(unix)]
#[test]
fn live_bun_missing_binary_returns_127() {
    let fixture = Fixture::new(false);
    fs::remove_file(fixture.root.join("tools/bun")).unwrap();
    fs::write(fixture.state.join("shine.env.toml"), "VALUE='published'").unwrap();
    let output = fixture
        .launcher()
        .env(
            "PATH",
            std::env::join_paths([
                fixture.root.join("tools"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ])
            .unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127));
    assert_eq!(
        fs::read_to_string(fixture.state.join("rendered/shell/demo/run.ts")).unwrap(),
        "published\n"
    );
}

// Wait for positive evidence that the launcher has read its inputs and owns
// the Shell domain lock while we hold its private admin lock.
fn while_launch_waits(f: &Fixture, mut command: Command, change: impl FnOnce()) -> Output {
    use std::time::{Duration, Instant};
    let tmp = f.root.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let blocker = fs::File::create(tmp.join("shine-admin.lockfile")).unwrap();
    blocker.try_lock().unwrap();
    let probe = fs::File::options()
        .read(true)
        .write(true)
        .open(f.state.join("shell-lifecycle.lock"))
        .unwrap();
    let mut child = command
        .env("TMPDIR", &tmp)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match probe.try_lock() {
            Err(fs::TryLockError::WouldBlock) => break,
            Err(error) => panic!("probing Shell lock: {error}"),
            Ok(()) => probe.unlock().unwrap(),
        }
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    change();
    drop(blocker);
    child.wait_with_output().unwrap()
}

#[test]
fn live_bun_receipt_is_read_after_operation_lock_is_acquired() {
    let f = Fixture::new(true);
    let output = while_launch_waits(&f, f.launcher(), || {
        let path = f.state.join("shell-manifest.toml");
        let mut manifest: shine_core::runtime::ShellManifest =
            toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        manifest.entries[0].env.clear();
        fs::write(path, toml::to_string(&manifest).unwrap()).unwrap();
    });
    assert!(f.assert_ok(output).contains("token=inherited-wrong"));
}

#[cfg(unix)]
#[path = "support/runtime_swap.rs"]
mod runtime_swap;

#[cfg(windows)]
#[path = "support/directory_link.rs"]
mod directory_link;

#[cfg(unix)]
#[test]
fn stage46_live_swap_blocks_publication_and_launch() {
    use runtime_swap::{duplicate, files};
    let f = Fixture::with_paths(
        true,
        |root, state| {
            fs::rename(state.join("presets"), root.join("external")).unwrap();
            state
        },
        Some("../external"),
    );
    let a = f.root.join("old");
    let b = f.root.join("new");
    let started = f.root.join("started");
    fs::write(f.state.join("shine.env.toml"), "VALUE='fresh'\n").unwrap();
    let held = duplicate(&f.state, &b, "shell");
    let before = files(&f.state);
    let mut command = f.launcher();
    command.env("PROBE_BUN_STARTED", &started);
    let out = while_launch_waits(&f, command, || {
        fs::rename(&f.state, &a).unwrap();
        fs::rename(&b, &f.state).unwrap();
    });
    assert!(!out.status.success() && !started.exists(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("retry"),
        "{out:?}"
    );
    assert_eq!(files(&a), before);
    assert_eq!(files(&f.state), before);
    drop(held);
    assert!(f.launch_ok().contains("script=fresh"));
}

#[test]
fn stage45_render_rejects_stale_user_inputs_but_loads_project_after_unlock() {
    let f = Fixture::new(true);
    let rendered = f.state.join("rendered/shell/demo/run.ts");
    let user = f.state.join("shine.env.toml");
    let project = f.root.join("project/shine.env.toml");
    for (route, value) in [("launch", "late"), ("render", "latest")] {
        let mut render = f.shine();
        render.args(["__shell-render", "shell/demo/run"]);
        let command = if route == "launch" {
            f.launcher()
        } else {
            render
        };
        let before = fs::read(&rendered).unwrap();
        let output = while_launch_waits(&f, command, || {
            fs::write(&user, format!("VALUE='{value}'\n")).unwrap();
        });
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{route}: {output:?}"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("configuration changed"));
        assert_eq!(fs::read(&rendered).unwrap(), before);
        let result = f.assert_ok(while_launch_waits(&f, f.launcher(), || {
            fs::write(
                &project,
                format!("TOKEN='project-{value}'\nVALUE='never-render'\n"),
            )
            .unwrap();
        }));
        assert!(
            result.contains(&format!("token=project-{value}")),
            "{result}"
        );
        assert_eq!(fs::read_to_string(&rendered).unwrap(), format!("{value}\n"));
    }
}

#[test]
fn stage45_pending_recovery_after_lock_wait_prevents_render_and_start() {
    let f = Fixture::new(true);
    let output = f.state.join("rendered/shell/demo/run.ts");
    let old = fs::read(&output).unwrap();
    let journal = f.state.join("shell-operation-journal.toml");
    let started = f.root.join("started");
    fs::write(f.state.join("shine.env.toml"), "VALUE='fresh'\n").unwrap();
    let mut command = f.launcher();
    command.env("PROBE_BUN_STARTED", &started);
    let result = while_launch_waits(&f, command, || fs::write(&journal, "interrupted").unwrap());
    assert!(!result.status.success() && !started.exists());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("failed to parse Shell operation journal"),
        "{result:?}"
    );
    assert_eq!(fs::read(&output).unwrap(), old);
    assert_eq!(fs::read(&journal).unwrap(), b"interrupted");
    fs::remove_file(journal).unwrap();
    assert!(f.launch_ok().contains("script=fresh"));
}

#[cfg(unix)]
#[test]
fn stage45_live_mode_only_repair_does_not_modify_a_hard_link_or_rewrite_bytes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let f = Fixture::new(false);
    let output = f.state.join("rendered/shell/demo/run.ts");
    let source = f.state.join("presets/shell/demo/run.ts");
    let outside = f.root.join("other/keep");
    let mode = |file: &Path| fs::metadata(file).unwrap().mode() & 0o777;
    fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&output, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&output, &outside).unwrap();
    let before = fs::metadata(&output).unwrap();
    f.launch_failure();
    assert_eq!(mode(&outside), 0o600);
    fs::remove_file(outside).unwrap();
    f.launch_ok();
    assert_eq!(mode(&output), 0o700);
    let after = fs::metadata(&output).unwrap();
    assert_eq!(before.ino(), after.ino());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(f.state.join("shine.env.toml"), "VALUE='fresh'\n").unwrap();
    assert!(f.launch_ok().contains("script=fresh"));
    assert_eq!(mode(&output), 0o600);
}

fn decrypt_probe_path(f: &Fixture) -> std::ffi::OsString {
    let tools = f.root.join("tools");
    fs::copy(
        PROBE_BINARY.0.join(executable("probe")),
        tools.join(executable("gpg")),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/bash", tools.join("bash")).unwrap();
    #[cfg(windows)]
    {
        std::env::join_paths([
            tools,
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32"),
        ])
        .unwrap()
    }
    #[cfg(unix)]
    {
        tools.into_os_string()
    }
}

fn wait_for_decryption(f: &Fixture, command: &mut Command) -> std::process::Child {
    use std::time::{Duration, Instant};
    let mut first = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f.root.join("waiting").exists() {
        if first.try_wait().unwrap().is_some() {
            panic!("no decryption: {:?}", first.wait_with_output().unwrap());
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    first
}

#[test]
fn f08_ordinary_and_live_bun_use_runtime_identity_for_project_ciphertext() {
    for (mode, template) in [("snapshot", false), ("live", true)] {
        let f = Fixture::with_root(true, |_, state| {
            fs::write(
                state.join("config.toml"),
                format!("schema_version=2\nexternal_shell_mode='{mode}'\n[env]\nVALUE='user'\n"),
            )
            .unwrap();
            if !template {
                let path = state.join("presets/shell/demo/shine.toml");
                let text = fs::read_to_string(&path).unwrap();
                fs::write(path, text.replace("transforms = ['template']\n", "")).unwrap();
            }
            state
        });
        let identity = f.state.join("age/identity.txt");
        fs::create_dir(f.state.join("age")).unwrap();
        fs::write(&identity, "runtime").unwrap();
        fs::copy(
            PROBE_BINARY.0.join(executable("probe")),
            f.root.join("tools").join(executable("age")),
        )
        .unwrap();
        for project in ["project", "other"] {
            let cwd = f.root.join(project);
            fs::create_dir(cwd.join("age")).unwrap();
            fs::write(cwd.join("age/identity.txt"), "decoy").unwrap();
            fs::write(
                cwd.join("shine.config.toml"),
                "[env]\nTOKEN_SECRET='age:cHJvamVjdA=='\n",
            )
            .unwrap();
            fs::write(cwd.join("shine.env.toml"), "VALUE='template'\n").unwrap();
            let out = f
                .launcher()
                .current_dir(&cwd)
                .env("PROBE_IDENTITY", &identity)
                .output()
                .unwrap();
            assert!(f.assert_ok(out).contains("token=decrypted"));
        }
    }
}

#[test]
fn stage45_live_bun_releases_both_locks_before_decryption_and_never_reverts_a_peer() {
    enum Outcome {
        Success,
        DecryptFailure,
        MissingBun,
        ReplacedRuntime,
    }
    for outcome in [
        Outcome::Success,
        Outcome::DecryptFailure,
        Outcome::MissingBun,
        Outcome::ReplacedRuntime,
    ] {
        let f = Fixture::with_root(true, |root, state| {
            // Windows cannot rename the runtime with open descendants. Switch
            // the junction independently of the handles held by the launcher.
            #[cfg(windows)]
            if matches!(outcome, Outcome::Success | Outcome::ReplacedRuntime) {
                let original = root.join("original");
                fs::rename(state, &original).unwrap();
                let link = root.join("active");
                directory_link::link_directory(&original, &link);
                return link;
            }
            #[cfg(unix)]
            let _ = root;
            state
        });
        let second = f.root.join("second");
        let rendered = f.state.join("rendered/shell/demo/run.ts");
        let user = f.state.join("shine.env.toml");
        let started = f.root.join("a.started");
        fs::create_dir(&second).unwrap();
        fs::write(
            second.join("shine.config.toml"),
            "[env]\nTOKEN='project-b'\nVALUE='not-b'\n",
        )
        .unwrap();
        fs::write(
            f.root.join("project/shine.env.toml"),
            "TOKEN_SECRET='Y2lwaGVydGV4dA=='\nVALUE='not-a'\n",
        )
        .unwrap();
        fs::write(&user, "VALUE='user-first'\n").unwrap();
        let path = decrypt_probe_path(&f);
        let mut a = f.launcher();
        let mut b = f.launcher();
        for cmd in [&mut a, &mut b] {
            // Only the locally compiled probe is available as a secret backend.
            cmd.env("PATH", path.as_os_str())
                .env("TMPDIR", &f.root)
                .env("TEMP", &f.root)
                .env("TMP", &f.root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
        a.env("PROBE_GATE", &f.root)
            .env("PROBE_BUN_STARTED", &started);
        if matches!(outcome, Outcome::DecryptFailure) {
            a.env("PROBE_FAIL", "1");
        }
        let first = wait_for_decryption(&f, &mut a);
        assert_eq!(fs::read_to_string(&rendered).unwrap(), "user-first\n");
        assert!(!started.exists());
        let before = fs::metadata(&rendered).unwrap().modified().unwrap();
        let expected = if matches!(outcome, Outcome::DecryptFailure | Outcome::MissingBun) {
            fs::write(&user, "VALUE='user-new'\n").unwrap();
            "user-new"
        } else {
            "user-first"
        };
        let peer = b.current_dir(second).output().unwrap();
        let published = fs::metadata(&rendered).unwrap().modified().unwrap();
        #[cfg(windows)]
        if matches!(outcome, Outcome::Success | Outcome::ReplacedRuntime) {
            let next = if matches!(outcome, Outcome::Success) {
                f.root.join("original")
            } else {
                f.root.join("other")
            };
            fs::remove_dir(&f.state).unwrap();
            directory_link::link_directory(&next, &f.state);
        }
        if matches!(outcome, Outcome::MissingBun) {
            // B has already used Bun. Only A's final spawn should fail.
            fs::remove_file(f.root.join("tools").join(executable("bun"))).unwrap();
        }
        if matches!(outcome, Outcome::ReplacedRuntime) {
            // The first caller has released both locks. It must not hand
            // its resolved values to a different installation's script.
            #[cfg(unix)]
            fs::rename(&f.state, f.root.join("original")).unwrap();
            fs::create_dir_all(rendered.parent().unwrap()).unwrap();
            fs::write(&rendered, "different installation").unwrap();
        }
        fs::write(f.root.join("release"), "").unwrap();
        let result = first.wait_with_output().unwrap();
        let text = f.assert_ok(peer);
        assert!(
            text.contains("token=project-b") && text.contains(&format!("script={expected}")),
            "{text}"
        );
        if matches!(outcome, Outcome::ReplacedRuntime) {
            assert!(!result.status.success() && !started.exists(), "{result:?}");
            assert!(
                String::from_utf8_lossy(&result.stderr).contains("retry"),
                "{result:?}"
            );
            assert_eq!(fs::read(&rendered).unwrap(), b"different installation");
            assert_eq!(
                fs::read(f.root.join("original/rendered/shell/demo/run.ts")).unwrap(),
                b"user-first\n"
            );
            continue;
        }
        assert_eq!(started.exists(), matches!(outcome, Outcome::Success));
        if !matches!(outcome, Outcome::Success) {
            assert!(!result.status.success() && result.stdout.is_empty());
            let error = String::from_utf8_lossy(&result.stderr);
            let message = if matches!(outcome, Outcome::MissingBun) {
                assert_eq!(result.status.code(), Some(127), "{result:?}");
                "Bun was not found"
            } else {
                "gpg decrypt failed"
            };
            assert!(
                error.contains(message)
                    && !error.contains("project-a")
                    && !error.contains("Y2lwaGVydGV4dA=="),
                "{error}"
            );
        } else {
            let text = f.assert_ok(result);
            assert!(
                text.contains("token=project-a") && text.contains("script=user-first"),
                "{text}"
            );
            assert_eq!(before, published);
        }
        assert_eq!(
            fs::read_to_string(&rendered).unwrap(),
            format!("{expected}\n")
        );
        assert_eq!(
            fs::metadata(&rendered).unwrap().modified().unwrap(),
            published
        );
    }
}

#[cfg(unix)]
fn wait_for_bun_pid(
    child: &mut std::process::Child,
    ready: &Path,
    deadline: std::time::Instant,
) -> i32 {
    while !ready.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !ready.exists() {
        child.kill().unwrap();
        let _ = child.wait();
        panic!("Bun did not become ready");
    }
    fs::read_to_string(ready).unwrap().parse().unwrap()
}

#[cfg(unix)]
fn wait_for_launcher_exit(
    child: &mut std::process::Child,
    pid: i32,
    deadline: std::time::Instant,
) -> Option<i32> {
    let mut status = None;
    while std::time::Instant::now() < deadline {
        status = child.try_wait().unwrap();
        if status.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if status.is_none() {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = child.wait(); // try_wait may already have reaped it; always complete child ownership.
    status.and_then(|status| status.code())
}

#[cfg(unix)]
fn assert_signal_reaps_bun(signal: i32, target_group: bool, expected_exit: i32) {
    use std::os::unix::process::CommandExt;
    let fixture = Fixture::new(false);
    let ready = fixture.root.join("ready");
    let mut command = fixture.shine();
    if target_group {
        command.process_group(0);
    }
    let mut child = command
        .args(["__shell-launch", "shell/demo/run", "--"])
        .env("PROBE_READY", &ready)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let pid = wait_for_bun_pid(&mut child, &ready, deadline);
    let launcher_pid = child.id() as i32;
    let target = if target_group {
        -launcher_pid
    } else {
        launcher_pid
    };
    let sent = unsafe { libc::kill(target, signal) };
    let exit = wait_for_launcher_exit(&mut child, pid, deadline);
    assert_eq!(sent, 0, "signal delivery failed");
    assert_eq!(exit, Some(expected_exit));
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "Bun remained alive");
}

#[cfg(unix)]
#[test]
fn live_bun_parent_signal_is_relayed_and_child_is_reaped() {
    assert_signal_reaps_bun(libc::SIGTERM, false, 143);
}

#[cfg(unix)]
#[test]
fn live_bun_foreground_group_interrupt_is_reaped() {
    assert_signal_reaps_bun(libc::SIGINT, true, 130);
}

#[cfg(unix)]
#[test]
fn live_bun_accepts_inherited_terminal_input() {
    use std::{io::Write, os::fd::FromRawFd};
    let fixture = Fixture::new(false);
    let (mut master, mut slave) = (-1, -1);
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
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let ready = fixture.root.join("stdin-ready");
    let mut command = fixture.shine();
    command
        .args(["__shell-launch", "shell/demo/run", "--"])
        .env("PROBE_READ_STDIN", "1")
        .env("PROBE_STDIN_READY", &ready)
        .stdin(slave)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !ready.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !ready.exists() {
        unsafe {
            libc::kill(child.id() as i32, libc::SIGKILL);
        }
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!("terminal child did not reach stdin: {output:?}");
    }
    master.write_all(b"terminal-input\n").unwrap();
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            unsafe {
                libc::kill(child.id() as i32, libc::SIGKILL);
            }
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            panic!("terminal child did not read input: {output:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = fixture.assert_ok(child.wait_with_output().unwrap());
    assert!(output.contains("input=terminal-input"), "{output}");
}

#[cfg(windows)]
fn unicode_state(root: &Path, state: PathBuf) -> PathBuf {
    let moved = root.join("新 state Ω & %PROBE_EXPAND% !").join(".shine");
    fs::create_dir(moved.parent().unwrap()).unwrap();
    fs::rename(state, &moved).unwrap();
    moved
}

#[cfg(windows)]
fn unicode_bun(live: bool, env: bool) -> Fixture {
    let f = Fixture::with_root(env, |root, state| {
        if !live {
            let config = state.join("config.toml");
            fs::write(
                &config,
                fs::read_to_string(&config)
                    .unwrap()
                    .replace("'live'", "'snapshot'"),
            )
            .unwrap();
        }
        unicode_state(root, state)
    });
    let manifest = fs::read_to_string(f.state.join("shell-manifest.toml")).unwrap();
    assert!(manifest.contains("windows-bun-utf8-v1"));
    fs::copy(f.state.join("bin/run.cmd"), f.root.join("entry.cmd")).unwrap();
    f
}

#[cfg(windows)]
#[test]
fn windows_bun_cmd_reports_missing_dependencies() {
    use std::os::windows::process::CommandExt;

    let f = unicode_bun(false, true);
    let tools = f.root.join("tools");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let path = std::env::join_paths([&tools, &system]).unwrap();
    for (binary, name) in [("bun.exe", "Bun"), ("shine.exe", "shine")] {
        fs::rename(tools.join(binary), tools.join("hidden")).unwrap();
        let out = f
            .command(Path::new("cmd.exe"))
            .creation_flags(0x08000000)
            .env("PATH", &path)
            .args(["/D", "/C", r"..\entry.cmd"])
            .output()
            .unwrap();
        fs::rename(tools.join("hidden"), tools.join(binary)).unwrap();
        assert_eq!(out.status.code(), Some(127), "{out:?}");
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!("{name} was not found")),
            "{out:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_bun_cmd_restores_distinct_console_pages() {
    use std::os::windows::process::CommandExt;

    let f = unicode_bun(false, false);
    let ps = r#""%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command"#;
    for (input, output) in [(936, 65001), (65001, 936)] {
        // Use fresh readers before and after CALL. chcp alone only reports the input page.
        let check = format!(
            "{ps} \"if ([Console]::InputEncoding.CodePage -ne {input} -or [Console]::OutputEncoding.CodePage -ne {output}) {{ exit 90 }}\" || exit /b 90"
        );
        fs::write(f.root.join("split.cmd"), format!(
            "@echo off\r\n\
             {ps} \"[Console]::InputEncoding=[Text.Encoding]::GetEncoding({input}); [Console]::OutputEncoding=[Text.Encoding]::GetEncoding({output})\" || exit /b 89\r\n\
             {check}\r\ncall ..\\entry.cmd\r\nset \"rc=%errorlevel%\"\r\n{check}\r\nexit /b %rc%\r\n"
        )).unwrap();
        let out = f
            .command(Path::new("cmd.exe"))
            .creation_flags(0x08000000)
            .env("PROBE_ROOT", "1")
            .env("PROBE_EXIT", "29")
            .args(["/D", "/V:OFF", "/C", r"..\split.cmd"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(29), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&format!("root={}", f.state.display()))
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_bun_cmd_preserves_unicode_paths_arguments_and_caller_page() {
    use std::os::windows::process::CommandExt;

    for (live, env) in [(true, true), (false, true), (false, false)] {
        let f = unicode_bun(live, env);
        for page in [936, 65001] {
            for call in [false, true] {
                let invocation = r#"..\entry.cmd "" "--" "two words""#;
                let runner = if call {
                    fs::write(f.root.join("driver.cmd"), format!(
                        "@echo off\r\ncall {invocation}\r\nset \"rc=%errorlevel%\"\r\nchcp >..\\page.txt\r\nexit /b %rc%\r\n"
                    )).unwrap();
                    r"..\driver.cmd"
                } else {
                    invocation
                };
                let out = f
                    .command(Path::new("cmd.exe"))
                    .creation_flags(0x08000000)
                    .env("PROBE_ROOT", "1")
                    .env("PROBE_EXIT", "29")
                    .args(["/D", "/V:OFF", "/C"])
                    .raw_arg(format!("chcp {page} <nul >nul && {runner}"))
                    .output()
                    .unwrap();
                assert_eq!(out.status.code(), Some(29), "{out:?}");
                assert!(String::from_utf8_lossy(&out.stderr).contains("probe stderr"));
                let text = String::from_utf8(out.stdout).unwrap();
                assert!(
                    text.contains(&format!("root={}", f.state.display())),
                    "{text}"
                );
                assert!(text.contains(if env {
                    "token=override"
                } else {
                    "token=inherited-wrong"
                }));
                assert_eq!(
                    text.lines()
                        .filter_map(|l| l.strip_prefix("arg="))
                        .collect::<Vec<_>>(),
                    ["", "2d2d", "74776f20776f726473"]
                );
                if call {
                    let actual = fs::read(f.root.join("page.txt")).unwrap();
                    assert!(
                        String::from_utf8_lossy(&actual)
                            .trim()
                            .ends_with(&page.to_string())
                    );
                }
            }
        }
        if !env {
            assert!(!f.root.join("shine.log").exists());
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_powershell_loads_both_unicode_profile_layers_without_reencoding_user_files() {
    let f = Fixture::with_root(true, |root, state| {
        let state = unicode_state(root, state);
        for (folder, bom) in [("WindowsPowerShell", ""), ("PowerShell", "\u{feff}")] {
            let dir = root.join("home/Documents").join(folder);
            fs::create_dir_all(&dir).unwrap();
            let profile = dir.join("Microsoft.PowerShell_profile.ps1");
            let path = state.join("shell").join("profile.ps1");
            fs::write(profile, format!(
                "{bom}# personal\r\n\r\n# >>> shine >>>\r\n. '{}'\r\n# <<< shine <<<\r\n# keep\r\n",
                path.display()
            )).unwrap();
        }
        state
    });
    let managed = fs::read(f.state.join("shell/profile.ps1")).unwrap();
    assert!(managed.starts_with(b"\xef\xbb\xbf"));
    let shadow = f.root.join("other/run.ps1");
    fs::write(&shadow, "exit 92\n").unwrap();
    for (shell, folder, bom) in [
        ("powershell.exe", "WindowsPowerShell", ""),
        ("pwsh.exe", "PowerShell", "\u{feff}"),
    ] {
        let path = f
            .root
            .join("home/Documents")
            .join(folder)
            .join("Microsoft.PowerShell_profile.ps1");
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with(&format!("{bom}# personal\r\n\r\n# >>> shine >>>"))
                && text.ends_with("# <<< shine <<<\r\n# keep\r\n"),
            "{text}"
        );
        assert!(text.strip_prefix(bom).unwrap().is_ascii());
        let mut command = f.command(Path::new(shell));
        // Get-Command expands 8.3 aliases in TEMP. Compare the resolved scripts
        // without bypassing PATH lookup or accepting a different run.ps1.
        command
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(
                r#"$ErrorActionPreference = 'Stop'
. $env:TEST_STARTUP
if ($env:TEST_SHADOW) { $env:Path = $env:TEST_SHADOW + ';' + $env:Path }
$actual = Get-Command run.ps1
$expected = Get-Item -LiteralPath $env:TEST_SCRIPT
if ($actual.CommandType -ne 'ExternalScript' -or $actual.Source -ne $expected.FullName) { exit 91 }
& run.ps1 'two words'
exit $LASTEXITCODE"#,
            )
            .env("TEST_STARTUP", path)
            .env_remove("TEST_SHADOW")
            .env("TEST_SCRIPT", f.state.join("bin").join("run.ps1"));
        match command.output() {
            Err(e) if shell == "pwsh.exe" && e.kind() == std::io::ErrorKind::NotFound => continue,
            other => assert!(f.assert_ok(other.unwrap()).contains("token=override")),
        }
        let rejected = command
            .env("TEST_SHADOW", f.root.join("other"))
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(91), "{shell}: {rejected:?}");
    }
}

#[cfg(windows)]
#[test]
fn live_bun_powershell_launcher_executes_with_literal_state_path() {
    let fixture = Fixture::new(true);
    assert_powershell_argv(&fixture, "override");
}

#[cfg(windows)]
#[test]
fn stage44_windows_ordinary_powershell_forwards_literal_arguments() {
    assert_powershell_argv(&ordinary_bun(true, true), "override");
    assert_powershell_argv(&ordinary_bun(false, false), "inherited-wrong");
}

#[cfg(windows)]
fn assert_powershell_argv(fixture: &Fixture, token: &str) {
    // Force the provider location to differ from the process directory, then
    // check both the child cwd and the project used by nested Shine.
    for shell in ["powershell.exe", "pwsh.exe"] {
        let mut command = fixture.command(Path::new(shell));
        command
            .current_dir(fixture.root.join("other"))
            .env("PROBE_NESTED", "1")
            .env("TEST_LAUNCHER", fixture.state.join("bin/run.ps1"))
            .env("TEST_PROJECT", fixture.root.join("project"));
        let entry = fixture.root.join("entry.ps1");
        fs::write(
            &entry,
            r#"$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $env:TEST_PROJECT
& $env:TEST_LAUNCHER '' '--' 'hello' 'space value' 'quote"value' 'trailing\' 'slash\"quote'
exit $LASTEXITCODE
"#,
        )
        .unwrap();
        let output = match command
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(entry)
            .output()
        {
            Err(e) if shell == "pwsh.exe" && e.kind() == std::io::ErrorKind::NotFound => continue,
            result => fixture.assert_ok(result.unwrap()),
        };
        assert!(
            output.contains(&format!("token={token}")),
            "{shell}: {output}"
        );
        assert!(output.contains("nested=override"), "{shell}: {output}");
        assert!(
            output
                .lines()
                .any(|line| line.starts_with("cwd=") && line.ends_with(r"\project")),
            "{shell}: {output}"
        );
        for arg in [
            "",
            "--",
            "hello",
            "space value",
            "quote\"value",
            "trailing\\",
            "slash\\\"quote",
        ] {
            let hex = arg
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert!(
                output.lines().any(|line| line == format!("arg={hex}")),
                "missing {arg:?}: {output}"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn stage44_windows_non_ascii_powershell_and_cmd_paths() {
    let f = Fixture::with_root(true, |root, state| {
        let new_path = root.join("René 中文");
        fs::rename(&state, &new_path).unwrap();
        new_path
    });
    assert_powershell_argv(&f, "override");
    // CMD reads batch literals using its active code page. Exercise a UTF-8
    // console separately from the BOM-sensitive Windows PowerShell reader.
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    fs::write(
        f.root.join("project/unicode.cmd"),
        "@echo off\r\nchcp 65001 >nul || exit /b 51\r\n\"%TEST_SHIM%\"\r\n",
    )
    .unwrap();
    let out = f
        .command(Path::new("cmd.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .env("TEST_SHIM", f.state.join("bin/run.cmd"))
        .args(["/D", "/V:OFF", "/C", "unicode.cmd"])
        .output()
        .unwrap();
    let text = f.assert_ok(out);
    assert!(
        text.contains("token=override") && text.contains("script=installed-template"),
        "{text}"
    );
}

#[test]
fn stage3_bun_declared_values_do_not_inherit_personal_values_from_a_retired_overlay() {
    let f = Fixture::new(true);
    fs::remove_file(f.root.join("project/shine.env.toml")).unwrap();
    let marker = f.root.join("project/shine.config.toml");
    fs::write(&marker, "presets_overlay_dir='gone'\n").unwrap();
    let direct = |policy: &str| {
        f.shine()
            .current_dir(f.root.join("project"))
            .args([
                "env",
                "run",
                "--no-workspace",
                "--with",
                "TOKEN=ALIAS",
                "--",
                "bun",
                policy,
            ])
            .arg(f.state.join("presets/shell/demo/run.ts"))
            .output()
            .unwrap()
    };
    for out in [
        f.launcher().output().unwrap(),
        direct("--no-install"),
        direct("--install=fallback"),
    ] {
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && String::from_utf8_lossy(&out.stderr).contains("legacy project overlay"),
            "{out:?}"
        );
    }
    assert!(f.assert_ok(direct("--one-off")).contains("token=installed"));
    fs::write(
        &marker,
        "presets_overlay_dir='gone'\n[env]\nTOKEN='project'\n",
    )
    .unwrap();
    assert!(f.launch_ok().contains("token=project"));
    assert!(
        f.assert_ok(direct("--no-install"))
            .contains("token=project")
    );
    let user = f.state.join("config.toml");
    let original = fs::read_to_string(&user).unwrap();
    fs::write(user, format!("{original}\nTOKEN_SECRET='YQ=='\n")).unwrap();
    for out in [f.launcher().output().unwrap(), direct("--no-install")] {
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && String::from_utf8_lossy(&out.stderr).contains("legacy project overlay"),
            "{out:?}"
        );
    }
}

#[test]
#[cfg(unix)]
fn stage43_live_bun_resolves_alias_before_parent_without_rewriting_resources() {
    let f = Fixture::with_root(true, |root, state| {
        let child = state.join("child");
        fs::create_dir(&child).unwrap();
        std::os::unix::fs::symlink(child, root.join("via")).unwrap();
        root.join("via/..")
    });
    let manifest = f.state.join("shell-manifest.toml");
    let before = fs::read_to_string(&manifest).unwrap();
    let receipt: toml::Value = toml::from_str(&before).unwrap();
    let entry = &receipt["entries"][0];
    assert_eq!(
        Path::new(entry["launcher_config_dir"].as_str().unwrap()),
        f.state.canonicalize().unwrap()
    );
    assert!(
        entry["rendered_path"]
            .as_str()
            .unwrap()
            .contains("/via/../rendered/")
    );
    assert!(f.launch_ok().contains("script=installed-template"));
    assert_eq!(fs::read_to_string(&manifest).unwrap(), before);
    assert!(!f.root.join("rendered").exists());
    f.assert_ok(
        f.shine()
            .args(["uninstall", "shell/demo/run", "--yes"])
            .output()
            .unwrap(),
    );
    assert!(!f.state.join("bin/run").exists());
}

#[test]
fn stage43_unknown_format_preserves_launcher_and_receipt() {
    let f = Fixture::new(true);
    let manifest = f.state.join("shell-manifest.toml");
    let broken = fs::read_to_string(&manifest).unwrap().replace(
        if cfg!(windows) {
            "live-bun-v3"
        } else {
            "live-bun-v2"
        },
        "future-format",
    );
    fs::write(&manifest, &broken).unwrap();
    let launcher = f.state.join(if cfg!(windows) {
        "bin/run.ps1"
    } else {
        "bin/run"
    });
    let bytes = fs::read(&launcher).unwrap();
    for args in [
        &["shell", "info", "demo/run"][..],
        &["upgrade", "--yes"],
        &["uninstall", "shell/demo/run", "--yes"],
        &["self", "uninstall", "--dry-run"],
    ] {
        let out = f.shine().args(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("launcher format"),
            "{out:?}"
        );
        assert_eq!(fs::read_to_string(&manifest).unwrap(), broken);
        assert_eq!(fs::read(&launcher).unwrap(), bytes);
    }
}

#[test]
#[cfg(unix)]
fn stage43_live_bun_independent_source_resolves_alias_before_parent() {
    for src in ["../sources", "../alias/.."] {
        let f = Fixture::with_paths(
            true,
            |root, state| {
                let dir = root.join("sources");
                fs::rename(state.join("presets"), &dir).unwrap();
                fs::create_dir(dir.join("child")).unwrap();
                std::os::unix::fs::symlink(dir.join("child"), root.join("alias")).unwrap();
                state
            },
            Some(src),
        );
        let path = f.state.join("shell-manifest.toml");
        let before = fs::read_to_string(&path).unwrap();
        assert!(
            before.contains(&format!("/project/{src}/shell/demo/run.ts")),
            "{before}"
        );
        for cwd in ["project", "other"] {
            let text = f.assert_ok(f.launcher().current_dir(f.root.join(cwd)).output().unwrap());
            assert!(text.contains("script=installed-template"), "{text}");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        let output = f.state.join("rendered/shell/demo/run.ts");
        let rendered = fs::read(&output).unwrap();
        let edited = before.replace(
            &format!("/project/{src}/shell/demo/run.ts"),
            &format!("/project/{src}/shell/demo/../../elsewhere.ts"),
        );
        fs::write(f.root.join("sources/elsewhere.ts"), "different").unwrap();
        fs::write(&path, edited).unwrap();
        f.launch_failure();
        assert_eq!(fs::read(output).unwrap(), rendered);
    }
}

fn ordinary_bun(env: bool, locked: bool) -> Fixture {
    Fixture::with_root(env, |_, state| {
        let dir = state.join("presets/shell/demo");
        let path = dir.join("shine.toml");
        let data = fs::read_to_string(&path).unwrap();
        fs::write(&path, data.replace("transforms = ['template']\n", "")).unwrap();
        if locked {
            fs::write(
                dir.join("package.json"),
                r#"{"dependencies":{"zod":"4.0.0"}}"#,
            )
            .unwrap();
            fs::write(dir.join("bun.lock"), "lockfileVersion = 1\n").unwrap();
            fs::create_dir_all(dir.join("node_modules/zod")).unwrap();
            fs::write(dir.join("node_modules/zod/index.js"), "export {}").unwrap();
        }
        state
    })
}

#[cfg(unix)]
enum Invocation {
    Launcher,
    Alias,
    ParentThenAlias,
    AliasThenParent,
    Manual,
}

#[cfg(unix)]
fn bun_swap(mode: &str, template: bool, invocation: Invocation) {
    use std::os::unix::fs::symlink;
    let parent_first = matches!(invocation, Invocation::ParentThenAlias);
    let alias_first = matches!(invocation, Invocation::AliasThenParent);
    let alias = matches!(invocation, Invocation::Alias) || parent_first || alias_first;
    let manual = matches!(invocation, Invocation::Manual);
    let install = |marker: &str, link: bool| {
        Fixture::with_root(true, |root, state| {
            let config = format!(
                "schema_version=2\nexternal_shell_mode='{mode}'\n[env]\nTOKEN='base'\nVALUE='user'\n"
            );
            fs::write(state.join("config.toml"), config).unwrap();
            let dir = state.join("presets/shell/demo");
            if !template {
                let path = dir.join("shine.toml");
                let metadata = fs::read_to_string(&path).unwrap();
                fs::write(path, metadata.replace("transforms = ['template']\n", "")).unwrap();
            }
            fs::write(dir.join("run.ts"), format!("{marker} @@VALUE@@\n")).unwrap();
            if alias_first {
                fs::create_dir(state.join("child")).unwrap();
            }
            if !link {
                return state;
            }
            let current = root.join("current");
            if alias_first {
                symlink(state.join("child"), &current).unwrap();
                current.join("..")
            } else {
                symlink(&state, &current).unwrap();
                if parent_first {
                    fs::create_dir(root.join("clean")).unwrap();
                    root.join("clean/../current")
                } else {
                    current
                }
            }
        })
    };
    let f = install("first", alias);
    let other = install("second", false);
    let path = decrypt_probe_path(&f);
    let started = f.root.join("started");
    let secret = "TOKEN_SECRET='Y2lwaGVydGV4dA=='\n";
    let user_only = alias && !alias_first;
    let input = if user_only {
        f.state.join("shine.env.toml")
    } else {
        f.root.join("project/shine.env.toml")
    };
    fs::write(input, secret).unwrap();

    // The original installation and an equivalent relink both remain valid.
    // With a user-only value use a cwd without any project inputs.
    for replace in [false, true] {
        let mut command = if manual {
            let mut cmd = f.shine();
            let independent = f.root.join("project/manual.ts");
            fs::write(&independent, "first manual").unwrap();
            cmd.current_dir(f.root.join("project"))
                .args([
                    "env",
                    "run",
                    "--no-workspace",
                    "--with",
                    "TOKEN=ALIAS",
                    "--",
                    "bun",
                    "--one-off",
                ])
                .arg(independent);
            cmd
        } else {
            f.launcher()
        };
        command
            .env("PROBE_GATE", &f.root)
            .env("PROBE_BUN_STARTED", &started)
            .env("PATH", &path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if user_only {
            command.current_dir(f.root.join("other"));
        }
        let child = wait_for_decryption(&f, &mut command);
        assert!(!started.exists());
        let refresh = (parent_first || alias_first) && !replace;
        if alias {
            let current = f.root.join("current");
            let original = fs::read_link(&current).unwrap();
            let new_target = if alias_first {
                other.state.join("child")
            } else {
                other.state.clone()
            };
            fs::remove_file(&current).unwrap();
            symlink(if replace { &new_target } else { &original }, &current).unwrap();
            if refresh {
                let tree = if template {
                    "rendered"
                } else if mode == "live" {
                    "presets"
                } else {
                    "installed"
                };
                let script = f.state.join(tree).join("shell/demo/run.ts");
                assert!(script.is_file(), "{script:?}");
                let temp = script.with_extension("tmp");
                fs::write(&temp, "first refreshed").unwrap();
                fs::rename(temp, script).unwrap();
            }
        } else if replace {
            fs::rename(&f.state, f.root.join("old")).unwrap();
            fs::rename(&other.state, &f.state).unwrap();
        }
        fs::write(f.root.join("release"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        if replace && !manual {
            assert!(
                !started.exists() && !output.status.success(),
                "{mode}, template={template}, alias={alias}: unexpected launch"
            );
            let message = String::from_utf8_lossy(&output.stderr);
            let reason = if parent_first || alias_first {
                "Bun script location changed"
            } else {
                "runtime directory changed"
            };
            assert!(
                output.stdout.is_empty() && message.contains(reason) && message.contains("retry")
            );
            assert!(!message.contains("project-a") && !message.contains("Y2lwaGVydGV4dA=="));
        } else {
            let text = f.assert_ok(output);
            if refresh {
                assert!(text.contains("script=first refreshed"));
            }
            assert!(
                started.exists()
                    && text.contains("token=project-a")
                    && text.contains("script=first ")
            );
            for name in ["waiting", "release", "started"] {
                fs::remove_file(f.root.join(name)).unwrap();
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn stage46_ordinary_snapshot_rechecks_before_bun() {
    bun_swap("snapshot", false, Invocation::Launcher);
}

#[cfg(unix)]
#[test]
fn stage46_ordinary_snapshot_template_rechecks_before_bun() {
    bun_swap("snapshot", true, Invocation::Launcher);
}

#[cfg(unix)]
#[test]
fn stage46_ordinary_live_rechecks_before_bun() {
    bun_swap("live", false, Invocation::Launcher);
}

#[cfg(unix)]
#[test]
fn stage46_ordinary_alias_rechecks_before_bun() {
    for (mode, template) in [("snapshot", false), ("snapshot", true), ("live", false)] {
        bun_swap(mode, template, Invocation::Alias);
    }
}

#[cfg(unix)]
#[test]
fn stage46_script_alias_snapshot() {
    bun_swap("snapshot", false, Invocation::ParentThenAlias);
}

#[cfg(unix)]
#[test]
fn stage46_script_alias_snapshot_template() {
    bun_swap("snapshot", true, Invocation::ParentThenAlias);
}

#[cfg(unix)]
#[test]
fn stage46_script_alias_live() {
    bun_swap("live", false, Invocation::ParentThenAlias);
}

#[cfg(unix)]
#[test]
fn stage46_script_alias_live_template() {
    bun_swap("live", true, Invocation::ParentThenAlias);
}

#[cfg(unix)]
#[test]
fn stage46_script_alias_before_parent() {
    for mode in ["snapshot", "live"] {
        for template in [false, true] {
            bun_swap(mode, template, Invocation::AliasThenParent);
        }
    }
}

#[cfg(unix)]
#[test]
fn stage46_independent_live_script_directory_is_bound_across_decryption() {
    let f = Fixture::with_paths(
        true,
        |root, state| {
            let dir = root.join("external/shell/demo");
            fs::rename(state.join("presets"), root.join("external")).unwrap();
            let metadata = dir.join("shine.toml");
            let text = fs::read_to_string(&metadata).unwrap();
            fs::write(&metadata, text.replace("transforms = ['template']\n", "")).unwrap();
            state
        },
        Some("../external"),
    );
    let tools = decrypt_probe_path(&f);
    fs::write(
        f.root.join("project/shine.env.toml"),
        "TOKEN_SECRET='Y2lwaGVydGV4dA=='\n",
    )
    .unwrap();
    let dir = f.root.join("external/shell/demo");
    let script = dir.join("run.ts");
    let started = f.root.join("started");
    for change in ["refresh", "directory", "missing"] {
        if change == "missing" {
            fs::remove_file(&script).unwrap();
        }
        let mut command = f.launcher();
        command
            .env("PROBE_GATE", &f.root)
            .env("PROBE_BUN_STARTED", &started)
            .env("PATH", &tools)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = wait_for_decryption(&f, &mut command);
        if change == "directory" {
            fs::rename(&dir, f.root.join("previous")).unwrap();
            fs::create_dir(&dir).unwrap();
        }
        let staged = dir.join("new.ts");
        fs::write(&staged, "fresh").unwrap();
        fs::rename(&staged, &script).unwrap();
        fs::write(f.root.join("release"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        if change == "refresh" {
            assert!(f.assert_ok(output).contains("script=fresh"));
            fs::remove_file(&started).unwrap();
        } else {
            assert!(
                !started.exists() && !output.status.success() && output.stdout.is_empty(),
                "{change}: unexpected launch"
            );
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("Bun script location changed")
            );
        }
        for name in ["waiting", "release"] {
            fs::remove_file(f.root.join(name)).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn stage46_unrelated_manual_bun_keeps_explicit_run_behavior() {
    bun_swap("live", false, Invocation::Manual);
}

#[test]
fn stage44_ordinary_declared_bun_binds_installation_and_preserves_the_invocation() {
    for locked in [false, true] {
        let f = ordinary_bun(true, locked);
        let args = [
            "",
            "--",
            "--config-dir",
            "two words",
            "single'quote",
            "中文",
        ];
        let out = f
            .launcher()
            .env("PROBE_ROOT", "1")
            .env("PROBE_EXIT", "27")
            .current_dir(f.root.join("other"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(27), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("probe stderr"));
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("token=installed"), "{text}");
        assert!(
            text.contains(&format!("root={}", f.state.display())),
            "{text}"
        );
        assert!(text.lines().any(|l| l == "undeclared="));
        assert!(text.contains(if locked {
            "mode=--install=fallback"
        } else {
            "mode=--no-install"
        }));
        assert_eq!(
            text.lines()
                .filter_map(|s| s.strip_prefix("arg="))
                .collect::<Vec<_>>(),
            args.map(|arg| arg.bytes().map(|b| format!("{b:02x}")).collect::<String>())
        );
        assert!(f.launch_ok().contains("token=override"));
        let manifest = fs::read_to_string(f.state.join("shell-manifest.toml")).unwrap();
        assert!(manifest.contains("runtime-bound-v1") && manifest.contains("schema_version = 3"));
        let marker = f.root.join("project/shine.config.toml");
        fs::write(marker, "presets_overlay_dir='retired'\n").unwrap();
        fs::remove_file(f.root.join("project/shine.env.toml")).unwrap();
        assert!(
            String::from_utf8_lossy(&f.launch_failure().stderr).contains("legacy project overlay")
        );
    }
}

#[test]
fn stage44_empty_bun_is_direct_and_nested_shine_uses_installation() {
    let f = ordinary_bun(false, false);
    fs::write(f.root.join("project/shine.config.toml"), "[").unwrap();
    let text = f.assert_ok(f.launcher().env("PROBE_ROOT", "1").output().unwrap());
    assert!(text.contains("token=inherited-wrong"), "{text}");
    assert!(!f.root.join("shine.log").exists());
    let out = f
        .launcher()
        .current_dir(f.root.join("other"))
        .env("PROBE_NESTED", "1")
        .output()
        .unwrap();
    let nested = f.assert_ok(out);
    assert!(nested.contains("nested=installed"), "{nested}");
    assert_eq!(
        fs::read_to_string(f.root.join("shine.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(text.contains(&format!("root={}", f.state.display())));
}

#[cfg(unix)]
#[test]
fn fish_profile_sources_native_live_only_after_successful_render() {
    let f = Fixture::uninstalled(false, |_, state| state);
    let fish = || {
        let mut cmd = f.command(Path::new("fish"));
        cmd.env("XDG_CONFIG_HOME", f.root.join("home/.config"))
            .env("XDG_DATA_HOME", f.root.join("home/.local/share"))
            .env("XDG_CACHE_HOME", f.root.join("home/.cache"))
            .env("PROFILE", f.state.join("shell/config.fish"));
        cmd
    };
    match fish().arg("--version").output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        out => assert!(out.unwrap().status.success()),
    }
    let dir = f.state.join("presets/shell/demo");
    fs::write(
        dir.join("shine.toml"),
        r#"[permission_defaults]
schema_version=2
opaque_code='unrestricted'
environment=[{name='VALUE',sensitivity='plain'}]
[[files]]
source='run.sh'
target='run'
needs_source=true
transforms=['template']
"#,
    )
    .unwrap();
    let script = dir.join("run.sh");
    fs::write(
        &script,
        "set -gx OBSERVED '@@VALUE@@'\nprintf '<%s>' $argv\nreturn 29\n",
    )
    .unwrap();
    for args in [
        &["trust", "grant", "shell/demo/run", "--development", "--yes"][..],
        &["install", "shell/demo/run", "--yes"],
    ] {
        f.assert_ok(
            f.shine()
                .env("SHELL", "/bin/fish")
                .args(args)
                .output()
                .unwrap(),
        );
    }
    let invoke = || {
        fish()
            .args([
                "-c",
                r#"source "$PROFILE"; or exit 70
functions -q run; or exit 71
function count; return 71; end
function test; return 72; end
set -gx OBSERVED untouched
run '' 'two words' --
echo "|$OBSERVED|$status|$SHINE_CONFIG_DIR""#,
            ])
            .output()
            .unwrap()
    };
    fs::write(f.state.join("shine.env.toml"), "VALUE='updated'\n").unwrap();
    let other = f.root.join("other");
    let ok = invoke();
    assert_eq!(
        String::from_utf8_lossy(&ok.stdout),
        format!("<><two words><-->|updated|29|{}\n", other.display()),
        "{ok:?}"
    );
    let rendered = f.state.join("rendered/shell/demo/run.sh");
    let before = fs::read(&rendered).unwrap();
    let launcher = f.state.join("bin/run");
    let held = f.state.join("held");
    fs::rename(&launcher, &held).unwrap();
    std::os::unix::fs::symlink(&rendered, &launcher).unwrap();
    fs::write(f.state.join("shine.env.toml"), "VALUE='retry'\n").unwrap();
    let swapped = invoke();
    assert_eq!(
        String::from_utf8_lossy(&swapped.stdout),
        format!("|untouched|1|{}\n", other.display()),
        "{swapped:?}"
    );
    assert_eq!(fs::read(&rendered).unwrap(), before);
    fs::rename(held, launcher).unwrap();
    assert!(f.assert_ok(invoke()).contains("|retry|29|"));
    let before = fs::read(&rendered).unwrap();
    fs::remove_file(script).unwrap();
    let failed = invoke();
    assert_eq!(
        String::from_utf8_lossy(&failed.stdout),
        format!("|untouched|1|{}\n", other.display()),
        "{failed:?}"
    );
    assert_eq!(fs::read(rendered).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn stage44_native_live_executes_and_sources_in_the_callers_shell() {
    use std::os::unix::fs::PermissionsExt;
    for source in [true, false] {
        let f = Fixture::with_root(false, |_, state| {
            let dir = state.join("presets/shell/demo");
            fs::write(dir.join("shine.toml"),format!("[permission_defaults]\nschema_version=2\nopaque_code='unrestricted'\nenvironment=[{{name='VALUE',sensitivity='plain'}}]\n[[files]]\nsource='run.sh'\ntarget='run'\nneeds_source={source}\ntransforms=['template']\n")).unwrap();
            let script = dir.join("run.sh");
            fs::write(&script,"#!/usr/bin/env bash\nexport STAGE44='@@VALUE@@'\nprintf 'args=<%s><%s><%s>\\n' \"$1\" \"$2\" \"$3\"\nreturn 29 2>/dev/null || exit 29\n").unwrap();
            fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
            state
        });
        fs::write(f.state.join("shine.env.toml"), "VALUE='updated'\n").unwrap();
        // Exercise the Fish handoff even on Unix runners without Fish.
        let render = || {
            f.shine()
                .args(["__shell-render", "--source-command", "--", "shell/demo/run"])
                .output()
                .unwrap()
        };
        let file = f.state.join("rendered/shell/demo/run.sh");
        let launcher = f.state.join("bin/run");
        let original = fs::read(&launcher).unwrap();
        let installed = fs::read(&file).unwrap();
        fs::write(&launcher, b"# changed").unwrap();
        let changed = render();
        assert!(!changed.status.success() && changed.stdout.is_empty());
        assert_eq!(fs::read(&file).unwrap(), installed);
        fs::write(&launcher, &original).unwrap();
        if source {
            for shell in ["bash", "zsh"] {
                if shell == "zsh" && !Path::new("/bin/zsh").exists() {
                    continue;
                }
                let out = f
                .command(Path::new(shell))
                .args([
                    if shell=="zsh" {"-fuc"} else {"-uc"},
                    r#". "$1" '' 'two words' --; code=$?; echo "$STAGE44/$code/$SHINE_CONFIG_DIR""#,
                    "probe",
                ])
                .arg(f.state.join("bin/run"))
                .output()
                .unwrap();
                let text = f.assert_ok(out);
                assert!(
                    text.contains(&format!("updated/29/{}", f.root.join("other").display())),
                    "{text}"
                );
                assert!(text.contains("args=<><two words><-->"));
            }
            assert_eq!(f.assert_ok(render()), format!("{}\n", file.display()));
        } else {
            let refused = render();
            assert!(!refused.status.success() && refused.stdout.is_empty());
            assert_eq!(fs::read(&file).unwrap(), installed);
            let out = f.launcher().args(["", "two words", "--"]).output().unwrap();
            assert_eq!(out.status.code(), Some(29), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stdout).contains("args=<><two words><-->"));
        }
        assert!(
            fs::read_to_string(f.state.join("rendered/shell/demo/run.sh"))
                .unwrap()
                .contains("updated")
        );
    }
}

#[test]
fn stage44_reserved_bun_targets_stop_before_value_resolution() {
    let f = Fixture::new(true);
    let user = f.state.join("shine.env.toml");
    fs::write(user, "TOKEN_SECRET='not-ciphertext-do-not-print'\n").unwrap();
    let manifest = f.state.join("shell-manifest.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    for target in ["SHINE_CONFIG_DIR", "SHINE_PRESETS"] {
        for token in [target.to_string(), format!("TOKEN={target}")] {
            let mut entry: shine_core::runtime::ShellManifest = toml::from_str(&original).unwrap();
            entry.entries[0].env = vec!["TOKEN=FIRST".into(), token.clone()];
            fs::write(&manifest, toml::to_string(&entry).unwrap()).unwrap();
            let ordinary = f
                .shine()
                .args([
                    "env",
                    "run",
                    "--no-workspace",
                    "--with",
                    "TOKEN=FIRST",
                    "--with",
                    &token,
                    "--",
                    "bun",
                    "--no-install",
                    "run.ts",
                ])
                .output()
                .unwrap();
            for out in [ordinary, f.launch_failure()] {
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(
                    !out.status.success()
                        && out.stdout.is_empty()
                        && err.contains("reserved")
                        && err.contains(target),
                    "{out:?}"
                );
                assert!(!err.contains("not-ciphertext-do-not-print"));
            }
        }
    }
}

#[test]
fn stage44_reserved_declarations_block_delivery_and_preserve_explicit_env_run() {
    let f = ordinary_bun(true, false);
    let script = f.state.join("presets/shell/demo/run.ts");
    let meta = script.with_file_name("shine.toml");
    let original = fs::read_to_string(&meta).unwrap();
    let manifest = f.state.join("shell-manifest.toml");
    let before = fs::read(&manifest).unwrap();
    for reserved in ["SHINE_CONFIG_DIR", "SHINE_PRESETS"] {
        fs::write(
            &meta,
            original.replace("target = 'ALIAS'", &format!("target = '{reserved}'")),
        )
        .unwrap();
        let out = f
            .shine()
            .args(["install", "shell/demo/run", "--dry-run"])
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("reserved"),
            "{out:?}"
        );
        assert_eq!(fs::read(&manifest).unwrap(), before);
    }
    let out = f
        .shine()
        .env("PROBE_ROOT", "1")
        .args([
            "env",
            "run",
            "--no-workspace",
            "--with",
            "TOKEN=SHINE_CONFIG_DIR",
            "--",
            "bun",
            "--one-off",
        ])
        .arg(script)
        .output()
        .unwrap();
    assert!(f.assert_ok(out).contains("root=installed"));
    f.assert_ok(
        f.shine()
            .args(["uninstall", "shell/demo/run", "--yes"])
            .output()
            .unwrap(),
    );
}

fn shared_commands(transformed_peer: bool) -> Fixture {
    let f = Fixture::uninstalled(false, |_, state| state);
    let path = f.state.join("presets/shell/demo/shine.toml");
    let mut metadata = fs::read_to_string(&path).unwrap();
    let peer = metadata[metadata.find("[[files]]").unwrap()..]
        .replace("target = 'run'", "target = 'other'");
    metadata.push_str(&if transformed_peer {
        peer
    } else {
        peer.replace("transforms = ['template']\n", "")
    });
    fs::write(path, metadata).unwrap();
    f
}

fn manage(f: &Fixture, args: &[&str]) {
    f.assert_ok(f.shine().args(args).output().unwrap());
}

#[test]
fn stage45_raw_live_command_is_not_a_shared_render_consumer() {
    let f = shared_commands(false);
    for target in ["shell/demo/run", "shell/demo/other"] {
        manage(&f, &["trust", "grant", target, "--development", "--yes"]);
    }
    manage(&f, &["install", "shell/demo", "--yes"]);
    assert!(f.launch_ok().contains("script=installed-template"));
    let other = f.assert_ok(f.named_launcher("other").output().unwrap());
    assert!(other.contains("script=@@VALUE@@"), "{other}");
}

#[test]
fn stage45_live_install_cannot_replace_an_unselected_snapshot_script() {
    let f = shared_commands(true);
    let config = f.state.join("config.toml");
    let live = fs::read_to_string(&config).unwrap();
    fs::write(&config, live.replace("'live'", "'snapshot'")).unwrap();
    manage(&f, &["trust", "grant", "shell/demo/run", "--yes"]);
    manage(&f, &["install", "shell/demo/run", "--yes"]);
    let receipt = f.state.join("shell-manifest.toml");
    let before = fs::read(&receipt).unwrap();
    fs::write(&config, &live).unwrap();
    manage(
        &f,
        &[
            "trust",
            "grant",
            "shell/demo/other",
            "--development",
            "--yes",
        ],
    );
    for template in ["new @@VALUE@@\n", "@@VALUE@@\n"] {
        fs::write(f.state.join("presets/shell/demo/run.ts"), template).unwrap();
        let out = f
            .shine()
            .args(["install", "shell/demo/other", "--yes"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert!(!f.state.join("shell-operation-journal.toml").exists());
        assert!(
            !f.state
                .join(if cfg!(windows) {
                    "bin/other.ps1"
                } else {
                    "bin/other"
                })
                .exists()
        );
        assert!(f.launch_ok().contains("script=installed-template"));
    }
    fs::write(&config, live.replace("'live'", "'snapshot'")).unwrap();
    manage(&f, &["install", "shell/demo/other", "--yes"]);
    manage(
        &f,
        &["trust", "grant", "shell/demo/run", "--development", "--yes"],
    );
    fs::write(&config, live).unwrap();
    fs::write(
        f.state.join("presets/shell/demo/run.ts"),
        "both @@VALUE@@\n",
    )
    .unwrap();
    manage(&f, &["upgrade", "shell/demo", "--yes"]);
    assert!(f.launch_ok().contains("script=both installed-template"));
    let entries: shine_core::runtime::ShellManifest =
        toml::from_str(&fs::read_to_string(receipt).unwrap()).unwrap();
    assert_eq!(entries.entries.len(), 2);
    assert!(
        entries
            .entries
            .iter()
            .all(|e| e.mode == shine_core::runtime::ExternalShellMode::Live)
    );
}

#[cfg(unix)]
#[test]
fn stage45_unrelated_special_bin_entry_does_not_block_live_render_or_upgrade() {
    let f = Fixture::new(false);
    let fifo = f.state.join("bin/unrelated");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    fs::write(f.state.join("shine.env.toml"), "VALUE='updated'").unwrap();
    assert!(f.launch_ok().contains("script=updated"));
    manage(&f, &["upgrade", "shell/demo", "--yes"]);
    assert!(fifo.exists());
}

#[test]
fn stage45_missing_receipt_does_not_release_a_shared_rendered_launcher() {
    let f = shared_commands(true);
    let config = f.state.join("config.toml");
    let live = fs::read_to_string(&config).unwrap();
    fs::write(&config, live.replace("'live'", "'snapshot'")).unwrap();
    manage(&f, &["trust", "grant", "shell/demo/run", "--yes"]);
    manage(&f, &["install", "shell/demo/run", "--yes"]);
    fs::remove_file(f.state.join("shell-manifest.toml")).unwrap();
    fs::write(&config, live).unwrap();
    fs::write(f.state.join("presets/shell/demo/run.ts"), "other @@VALUE@@").unwrap();
    manage(
        &f,
        &[
            "trust",
            "grant",
            "shell/demo/other",
            "--development",
            "--yes",
        ],
    );
    let metadata = f.state.join("presets/shell/demo/shine.toml");
    let contents = fs::read_to_string(&metadata).unwrap();
    let (defaults, _) = contents.split_once("[[files]]").unwrap();
    let (_, other) = contents.rsplit_once("[[files]]").unwrap();
    for catalog in [contents.clone(), format!("{defaults}[[files]]{other}")] {
        fs::write(&metadata, catalog).unwrap();
        let out = f
            .shine()
            .args(["install", "shell/demo/other", "--yes"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("another command uses this rendered Shell script"),
            "{out:?}"
        );
        assert!(f.launch_ok().contains("script=installed-template"));
    }
}

#[test]
fn stage45_shared_transform_order_is_reviewed_even_for_equal_bytes() {
    for mode in ["live", "snapshot"] {
        let f = shared_commands(true);
        let config = f.state.join("config.toml");
        fs::write(
            &config,
            fs::read_to_string(&config)
                .unwrap()
                .replace("'live'", &format!("'{mode}'")),
        )
        .unwrap();
        let dir = f.state.join("presets/shell/demo");
        let metadata = dir.join("shine.toml");
        let equal = fs::read_to_string(&metadata)
            .unwrap()
            .replace("['template']", "['template','jsonc-to-json']");
        let other = equal.replacen(
            "['template','jsonc-to-json']",
            "['jsonc-to-json','template']",
            1,
        );
        fs::write(dir.join("run.ts"), r#"{"value":"@@VALUE@@"}"#).unwrap();
        let grant = || {
            for target in ["shell/demo/run", "shell/demo/other"] {
                manage(&f, &["trust", "grant", target, "--development", "--yes"]);
            }
        };
        fs::write(&metadata, &other).unwrap();
        grant();
        let rendered = f.state.join("rendered/shell/demo/run.ts");
        let receipt = f.state.join("shell-manifest.toml");
        let blocked = |command: &str| {
            let out = f
                .shine()
                .args([command, "shell/demo", "--yes"])
                .output()
                .unwrap();
            assert!(!out.status.success(), "{mode} {command}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("same transforms"),
                "{out:?}"
            );
            assert!(!f.state.join("shell-operation-journal.toml").exists());
        };
        blocked("install");
        assert!(!rendered.exists() && !receipt.exists());
        fs::write(&metadata, &equal).unwrap();
        grant();
        manage(&f, &["install", "shell/demo", "--yes"]);
        let before = (fs::read(&receipt).unwrap(), fs::read(&rendered).unwrap());
        for conflict in [
            other,
            equal.replacen("['template','jsonc-to-json']", "['jsonc-to-json']", 1),
        ] {
            fs::write(&metadata, conflict).unwrap();
            grant();
            for _ in 0..2 {
                blocked("upgrade");
                assert_eq!(
                    (fs::read(&receipt).unwrap(), fs::read(&rendered).unwrap()),
                    before
                );
            }
        }
        fs::write(&metadata, &equal).unwrap();
        grant();
        manage(&f, &["upgrade", "shell/demo", "--yes"]);
        for cmd in ["run", "other"] {
            assert!(
                f.assert_ok(f.named_launcher(cmd).output().unwrap())
                    .contains("installed-template")
            );
        }
    }
}
