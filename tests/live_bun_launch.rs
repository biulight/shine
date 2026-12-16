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
        let fixture = Self { root, state };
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
        #[cfg(unix)]
        {
            self.command(&self.state.join("bin/run"))
        }
        #[cfg(windows)]
        {
            let mut command = self.command(Path::new("cmd.exe"));
            let entry = self.root.join("entry.cmd");
            fs::copy(self.state.join("bin/run.cmd"), &entry).unwrap();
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
}

#[cfg(unix)]
#[test]
fn live_bun_receipt_is_read_after_operation_lock_is_acquired() {
    use shine_core::runtime::{PrivilegedFileSystemHost, RealHost};
    let fixture = Fixture::new(true);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let guard = runtime
        .block_on(RealHost.acquire_privileged_operation())
        .unwrap();
    let mut child = fixture
        .launcher()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(child.try_wait().unwrap().is_none());
    let path = fixture.state.join("shell-manifest.toml");
    let mut manifest: shine_core::runtime::ShellManifest =
        toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    manifest.entries[0].env.clear();
    fs::write(path, toml::to_string(&manifest).unwrap()).unwrap();
    drop(guard);
    let output = fixture.assert_ok(child.wait_with_output().unwrap());
    assert!(output.contains("token=inherited-wrong"), "{output}");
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
        } else {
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
