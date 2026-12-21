//! Exercise installed proxy state in place. Only explicitly selected tests run the
//! independently built v2.14.2 binary. Never download or discover it on PATH.
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CURRENT: &str = env!("CARGO_BIN_EXE_shine");

#[path = "support/proxy_history.rs"]
mod history;

struct Case(PathBuf);

// Old releases read SHINE_CONFIG_DIR as Unicode. Never let a failed conversion
// select a default home, or a temporary directory alias hide an enclosing project.
fn isolated_parent(temp: &Path) -> std::io::Result<PathBuf> {
    if temp.to_str().is_none() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let physical = temp.canonicalize()?;
    #[cfg(unix)]
    let root = physical.clone();
    #[cfg(windows)]
    let root = std::path::absolute(temp)?;
    if physical.to_str().is_none()
        || root.to_str().is_none()
        || env::split_paths(&root).ne([root.clone()])
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    // Windows can retain the junction spelling in the child process's cwd.
    for parent in physical.ancestors().chain(root.ancestors()) {
        for name in ["shine.config.toml", "shine.workspace.toml"] {
            match fs::symlink_metadata(parent.join(name)) {
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e),
                Ok(_) => {
                    return Err(std::io::Error::other(
                        "choose a temporary directory outside projects and workspaces",
                    ));
                }
            }
        }
    }
    Ok(root)
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Case {
    fn new() -> Self {
        Self::named("shine-upgrade")
    }

    fn named(prefix: &str) -> Self {
        let root = isolated_parent(&env::temp_dir())
            .unwrap()
            .join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let case = Self(root);
        for dir in [
            "home/roaming",
            "home/local",
            "tmp",
            "runtime",
            "project",
            "outside",
            "tools",
        ] {
            fs::create_dir_all(case.0.join(dir)).unwrap();
        }
        case.write("project/shine.workspace.toml", "version = 2\n");
        case.write("project/shine.config.toml", "[env]\nLOCATION='project'\n");
        case.write(
            "runtime/config.toml",
            "schema_version=2\n[env]\nLOCATION='user'\n",
        );
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        case.write(
            "runtime/update-check.json",
            &format!(r#"{{"latest_version":"2.14.2","checked_at_unix_secs":{now}}}"#),
        );
        case
    }

    fn write(&self, path: &str, contents: &str) {
        fs::write(self.0.join(path), contents).unwrap();
    }

    fn command(&self, binary: &Path, inside: bool) -> Command {
        let mut cmd = Command::new(binary);
        cmd.env_clear();
        #[cfg(windows)]
        for key in ["SystemRoot", "WINDIR", "SystemDrive", "PATHEXT", "ComSpec"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in ["HOME", "USERPROFILE"] {
            cmd.env(key, self.0.join("home"));
        }
        for key in ["TMP", "TEMP", "TMPDIR"] {
            cmd.env(key, self.0.join("tmp"));
        }
        cmd.current_dir(self.0.join(if inside { "project" } else { "outside" }))
            .env("APPDATA", self.0.join("home/roaming"))
            .env("LOCALAPPDATA", self.0.join("home/local"))
            .env("XDG_CONFIG_HOME", self.0.join("home/.config"))
            .env("SHINE_CONFIG_DIR", self.0.join("runtime"))
            .env("PATH", self.0.join("tools"))
            .env("NO_COLOR", "1");
        cmd
    }

    fn run(&self, cmd: &mut Command, expected: i32) -> (String, String) {
        let (out, err) = self.capture(cmd, Stdio::null(), expected);
        (
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn capture(&self, cmd: &mut Command, stdin: Stdio, expected: i32) -> (Vec<u8>, Vec<u8>) {
        // Files cannot fill a pipe or keep a reader waiting after a timeout.
        let stdout = self.0.join("stdout");
        let stderr = self.0.join("stderr");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(cmd, 0);
        let mut child = cmd
            .stdin(stdin)
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .expect("start isolated CLI");
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                #[cfg(unix)]
                // SAFETY: the unreaped child leads a private process group created above.
                unsafe {
                    if libc::killpg(child.id() as i32, libc::SIGKILL) != 0 {
                        eprintln!(
                            "process group cleanup failed: {}",
                            std::io::Error::last_os_error()
                        );
                    }
                }
                #[cfg(windows)]
                match Command::new(
                    PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32/taskkill.exe"),
                )
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .status()
                {
                    Ok(status) if status.success() => (),
                    result => eprintln!("process tree cleanup failed: {result:?}"),
                }
                let _ = child.kill();
                child.wait().unwrap();
                panic!("isolated CLI timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let stdout = fs::read(stdout).unwrap();
        let stderr = fs::read(stderr).unwrap();
        let out = String::from_utf8_lossy(&stdout);
        let err = String::from_utf8_lossy(&stderr);
        assert!(
            !out.contains("PRIVATE_CANARY") && !err.contains("PRIVATE_CANARY"),
            "fixture value in CLI output"
        );
        assert_eq!(status.code(), Some(expected), "{out}\n{err}");
        (stdout, stderr)
    }

    fn check_scopes(&self, binary: &Path) {
        for (inside, expected) in [(false, "user"), (true, "project")] {
            let (output, _) = self.run(
                self.command(binary, inside)
                    .args(["env", "get", "LOCATION"]),
                0,
            );
            assert_eq!(output.trim(), expected);
        }
        assert!(!self.0.join("home/.shine").exists());
    }

    fn old_cli(&self) -> PathBuf {
        let old = PathBuf::from(
            env::var_os("SHINE_TEST_V2142").expect("set SHINE_TEST_V2142 to a trusted v2.14.2 CLI"),
        );
        assert!(
            old.is_absolute() && old.is_file(),
            "expected an absolute path to a v2.14.2 executable"
        );
        let current = Path::new(CURRENT);
        assert!(!same_file::is_same_file(&old, current).unwrap());
        let old_hash = digest(&old);
        let current_hash = digest(current);
        assert_ne!(old_hash, current_hash, "identical CLI builds");
        let (version, _) = self.run(self.command(&old, false).arg("--version"), 0);
        assert_eq!(
            version.trim(),
            "shine 2.14.2 (bf70cf183 2026-12-15)",
            "build from the exact v2.14.2 tag with Git provenance"
        );
        // The development CLI can still have package version 2.14.2.
        for (binary, historical) in [(old.as_path(), true), (current, false)] {
            let (help, _) = self.run(
                self.command(binary, false)
                    .args(["env", "proxy", "install", "--help"]),
                0,
            );
            assert_eq!(help.contains("--project"), historical);
            assert_eq!(help.contains("--expect-target"), !historical);
        }
        eprintln!("CLI SHA-256: v2.14.2={old_hash} current={current_hash}");
        old
    }
}

fn digest(path: &Path) -> String {
    let mut file = fs::File::open(path).unwrap();
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            return shine_core::digest::encode_sha256(&hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

#[test]
fn temporary_parent_checks_both_discovery_walks() {
    let case = Case::new();
    let nested = case.0.join("parent/tmp");
    fs::create_dir_all(&nested).unwrap();
    let alias = case.0.join("link/alias");
    fs::create_dir(case.0.join("link")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(nested, &alias).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .current_dir(&case.0)
            .args(["/d", "/c", "mklink", "/J", r"link\alias", r"parent\tmp"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(isolated_parent(&alias).is_ok());
    for dir in [
        "parent",
        #[cfg(windows)]
        "link",
    ] {
        for name in ["shine.config.toml", "shine.workspace.toml"] {
            let path = case.0.join(dir).join(name);
            fs::write(&path, "").unwrap();
            assert!(isolated_parent(&alias).is_err());
            fs::remove_file(path).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn temporary_parent_rejects_lossy_overrides_and_extra_path_entries() {
    use std::os::unix::ffi::OsStrExt;
    let case = Case::new();
    for name in [b"bad\xff".as_slice(), b"bad:dir"] {
        let path = case.0.join(std::ffi::OsStr::from_bytes(name));
        // Some filesystems cannot even create a non-Unicode directory.
        if path.to_str().is_some() {
            fs::create_dir(&path).unwrap();
        }
        assert_eq!(
            isolated_parent(&path).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}

#[test]
fn isolated_cli_uses_fixture_runtime_and_project() {
    Case::new().check_scopes(Path::new(CURRENT));
}

#[test]
#[ignore = "requires SHINE_TEST_V2142 built from the trusted v2.14.2 tag"]
fn both_cli_generations_read_the_same_isolated_inputs() {
    let case = Case::new();
    let old = case.old_cli();
    case.check_scopes(&old);
    case.check_scopes(Path::new(CURRENT));
}
