//! Session cleanup through the real CLI, without a network connection.
#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        // Keep Unix socket paths within macOS's sockaddr_un limit.
        let root = PathBuf::from("/tmp").join(format!("ss-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("bin")).unwrap();
        Self(root)
    }

    fn run(&self, state: &std::path::Path) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_shine"))
            .args(["ssh", "fixture.invalid"])
            .current_dir(&self.0)
            .env("SHINE_CONFIG_DIR", state)
            .env_remove("SHINE_PRESETS")
            .env("PATH", self.0.join("bin"))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    async fn local_status(&self, session: &str, socket: &std::path::Path) -> std::process::Output {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_shine"))
            .args(["local", "status"])
            .current_dir(&self.0)
            .env("SHINE_CONFIG_DIR", self.0.join("state"))
            .env("SHINE_SSH_SESSION", session)
            .env("SHINE_SSH_TOKEN", "fixture-token")
            .env("SHINE_SSH_REMOTE_SOCK", socket)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .unwrap()
    }

    fn assert_no_sessions(state: &std::path::Path) {
        let sessions = state.join("run/ssh");
        assert!(
            !sessions.exists() || fs::read_dir(&sessions).unwrap().next().is_none(),
            "session resources remain in {}",
            sessions.display()
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mirror_upload_checks_the_receiving_runtime_before_handshake() {
    let f = Fixture::new();
    let state = f.0.join("state");
    let mirror = state.join("overlay");
    fs::create_dir_all(&mirror).unwrap();
    for (destination, dry_run) in [(None, false), (Some("nested/new"), false), (None, true)] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_shine"));
        cmd.current_dir(&mirror)
            .env("SHINE_CONFIG_DIR", &state)
            .env("SHINE_SSH_SESSION", "fixture")
            .env("SHINE_SSH_TOKEN", "test")
            .env("SHINE_SSH_REMOTE_SOCK", f.0.join("absent.sock"))
            .args(["local", "upload", "input", "--force", "--scp"]);
        if let Some(path) = destination {
            cmd.arg(path);
        }
        if dry_run {
            cmd.arg("--dry-run");
        }
        let output = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success()
                && err.contains(if dry_run {
                    "could not reach"
                } else {
                    "managed mirrors"
                }),
            "{err}"
        );
        assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
    }
}

#[test]
fn mirror_ssh_refuses_redirected_session_before_listener_or_command() {
    let fixture = Fixture::new();
    let state = fixture.0.join("s");
    let mirror = state.join("overlay");
    fs::create_dir_all(&mirror).unwrap();
    std::os::unix::fs::symlink(&mirror, state.join("run")).unwrap();
    let ssh = fixture.0.join("bin/ssh");
    fs::write(&ssh, "#!/bin/sh\necho called > marker\n").unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let output = fixture.run(&state);
    assert!(
        !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains("managed mirrors"),
        "{output:?}"
    );
    assert!(!fixture.0.join("marker").exists());
    assert_eq!(fs::read_dir(mirror).unwrap().count(), 0);
}

#[test]
fn ssh_setup_failures_clean_up_session_resources() {
    for (state_dir, diagnostic) in [
        ("s".to_owned(), "failed to start ssh"),
        ("a".repeat(110), "binding local transfer socket"),
    ] {
        let fixture = Fixture::new();
        let state = fixture.0.join(state_dir);
        let output = fixture.run(&state);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{output:?}"
        );
        Fixture::assert_no_sessions(&state);
    }
}

#[test]
fn ssh_nonzero_exit_cleans_session_before_propagating_status() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("shine.config.toml"), "bad=[").unwrap();
    let ssh = fixture.0.join("bin/ssh");
    fs::write(&ssh, "#!/bin/sh\nexit 17\n").unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let state = fixture.0.join("s");
    let output = fixture.run(&state);
    assert_eq!(output.status.code(), Some(17), "{output:?}");
    Fixture::assert_no_sessions(&state);
}

// The master retains the PTY's settings even after macOS revokes the slave on session exit.
fn tty_settings(master: &fs::File) -> libc::termios {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};
    let mut settings = MaybeUninit::uninit();
    assert_eq!(
        unsafe { libc::tcgetattr(master.as_raw_fd(), settings.as_mut_ptr()) },
        0
    );
    unsafe { settings.assume_init() }
}

fn pty_pair() -> (fs::File, fs::File) {
    use std::os::fd::{AsRawFd, FromRawFd};

    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty initializes both descriptors on success.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: each returned descriptor is now owned by one File.
    let (master, slave) = unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );
    }
    (master, slave)
}

#[cfg(target_os = "linux")]
#[test]
fn only_broker_ssh_gets_nonblocking_terminal_input() {
    let fixture = Fixture::new();
    let state = fixture.0.join("s");
    let ssh = fixture.0.join("bin/ssh");
    // Keep a copy of the child's stdin while the shell reads its Linux descriptor flags.
    fs::write(
        &ssh,
        r#"#!/bin/sh
test -t 0 || exit 1
exec 3<&0
while read -r key value; do
    if [ "$key" = flags: ]; then echo "$value"; exit 0; fi
done < /proc/self/fdinfo/3
exit 1
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let (_master, slave) = pty_pair();
    for broker in [true, false] {
        let output = Command::new(env!("CARGO_BIN_EXE_shine"))
            .arg("ssh")
            .args(broker.then_some("--secret-broker"))
            .args(["--", "fixture.invalid"])
            .current_dir(&fixture.0)
            .env("HOME", &fixture.0)
            .env("SHINE_CONFIG_DIR", &state)
            .env_remove("SHINE_PRESETS")
            .env("PATH", fixture.0.join("bin"))
            .stdin(slave.try_clone().unwrap())
            .output()
            .unwrap();
        let flags = i32::from_str_radix(success_stdout(output).trim(), 8).unwrap();
        assert_eq!(flags & libc::O_NONBLOCK != 0, broker);
        Fixture::assert_no_sessions(&state);
    }
}

#[test]
fn sigint_during_osc_restores_termios_and_stops_the_command() {
    use std::{
        io::Read,
        os::{
            fd::AsRawFd,
            unix::process::{CommandExt, ExitStatusExt},
        },
    };

    for args in [&["theme", "sync"][..], &["ssh", "fixture.invalid"]] {
        let fixture = Fixture::new();
        let state = fixture.0.join("s");
        fs::create_dir(&state).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        fs::write(
            state.join("update-check.json"),
            serde_json::json!({
                "latest_version": env!("CARGO_PKG_VERSION"), "checked_at_unix_secs": now.as_secs()
            })
            .to_string(),
        )
        .unwrap();
        let ssh = fixture.0.join("bin/ssh");
        fs::write(&ssh, "#!/bin/sh\n: > ssh-started\n").unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();

        let (mut master, slave) = pty_pair();
        let mut settings = tty_settings(&master);
        settings.c_lflag |= libc::ECHO | libc::ICANON;
        settings.c_cc[libc::VMIN] = 3;
        settings.c_cc[libc::VTIME] = 7;
        assert_eq!(
            unsafe { libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &settings) },
            0
        );
        let before = tty_settings(&master);

        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command
            .args(args)
            .current_dir(&fixture.0)
            .env("SHINE_CONFIG_DIR", &state)
            .env("HOME", &fixture.0)
            .env("PATH", fixture.0.join("bin"))
            .env("TERM", "xterm-256color")
            .env_remove("COLORFGBG")
            .env_remove("SHINE_TERMINAL_THEME")
            .env_remove("SHINE_PRESETS")
            .stdin(slave);
        // SAFETY: only session/TTY and signal syscalls run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0
                    || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0
                    || libc::signal(libc::SIGINT, libc::SIG_DFL) == libc::SIG_ERR
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        let mut pollfd = libc::pollfd {
            fd: master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let query = b"\x1b]11;?\x1b\\";
        for expected in query {
            assert_eq!(
                unsafe { libc::poll(&mut pollfd, 1, 5000) },
                1,
                "waiting for OSC query: {args:?}"
            );
            let mut byte = [0];
            master.read_exact(&mut byte).unwrap();
            assert_eq!(byte[0], *expected);
        }
        assert_eq!(unsafe { libc::kill(child.id() as _, libc::SIGINT) }, 0);
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGINT), "{args:?}: {status}");
        let after = tty_settings(&master);
        assert_eq!(after.c_iflag, before.c_iflag);
        assert_eq!(after.c_oflag, before.c_oflag);
        assert_eq!(after.c_cflag, before.c_cflag);
        assert_eq!(after.c_lflag, before.c_lflag);
        assert_eq!(after.c_cc, before.c_cc);
        #[cfg(target_os = "linux")]
        assert_eq!(after.c_line, before.c_line);
        assert_eq!(unsafe { libc::cfgetispeed(&after) }, unsafe {
            libc::cfgetispeed(&before)
        });
        assert_eq!(unsafe { libc::cfgetospeed(&after) }, unsafe {
            libc::cfgetospeed(&before)
        });
        assert!(!fixture.0.join("ssh-started").exists());
        Fixture::assert_no_sessions(&state);
    }
}

#[test]
fn f16_scp_upload_never_hands_off_an_unchecked_child() {
    for (host, flags, rsync) in [
        ("fixture.invalid", &["--scp"][..], "/usr/bin/true"),
        ("fixture.invalid", &[][..], "/usr/bin/false"),
        ("2001:db8::1", &[][..], "/usr/bin/true"),
    ] {
        let fixture = Fixture::new();
        let root = &fixture.0;
        let mut command = upload_command(&fixture, root, root, &[], host);
        let dest = root.join("receive");
        fs::create_dir(&dest).unwrap();
        fs::write(root.join("report.txt"), "source").unwrap();
        let protected = root.join("s/config-write.lock");
        let held = fs::File::create(&protected).unwrap();
        held.try_lock().unwrap();
        std::os::unix::fs::symlink(&protected, dest.join("report.txt")).unwrap();
        command
            .env("SHINE_TEST_RSYNC", rsync)
            .arg("*.txt")
            .arg(&dest)
            .args(flags);
        let output = command.output().unwrap();
        assert!(
            !root.join("scp-argv").exists(),
            "{host} {flags:?}: {output:?}"
        );
        assert!(
            !output.status.success()
                && String::from_utf8_lossy(&output.stderr).contains("use rsync"),
            "{output:?}"
        );
        let preview = command.arg("--dry-run").output().unwrap();
        assert!(
            preview.status.success()
                && String::from_utf8_lossy(&preview.stdout).contains("via scp"),
            "{preview:?}"
        );
        assert!(!root.join("scp-argv").exists());
        assert_eq!(fs::read(&protected).unwrap(), b"");
    }
}

#[test]
fn upload_glob_in_a_bracketed_session_directory_selects_only_its_files() {
    assert_upload_glob("logs/[ab]/*.txt", "project[1]");
}

#[test]
fn upload_glob_in_a_bracketed_home_selects_only_its_files() {
    assert_upload_glob("~/logs/[ab]/*.txt", "home[1]");
}

fn assert_upload_glob(pattern: &str, selected: &str) {
    let fixture = Fixture::new();
    let root = fixture.0.canonicalize().unwrap();
    for dir in ["project[1]", "project1", "home[1]", "home1"] {
        for sub in ["a", "b", "c"] {
            let logs = root.join(dir).join("logs").join(sub);
            fs::create_dir_all(&logs).unwrap();
            fs::write(logs.join(format!("{sub}.txt")), dir).unwrap();
        }
    }
    let output = upload_command(
        &fixture,
        &root.join("project[1]"),
        &root.join("home[1]"),
        &["-S", "/tmp/dev.sock"],
        "fixture.invalid",
    )
    .args([pattern, "/fixture"])
    .output()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let args = captured_args(&fixture, "rsync");
    let (_, operands) = args.split_at(args.iter().position(|arg| arg == "--").unwrap() + 1);
    assert_eq!(
        operands.last().map(String::as_str),
        Some("fixture.invalid:/fixture")
    );
    let sources: Vec<_> = operands[..operands.len() - 1]
        .iter()
        .map(PathBuf::from)
        .collect();
    let logs = root.join(selected).join("logs");
    assert_eq!(sources, [logs.join("a/a.txt"), logs.join("b/b.txt")]);
}

#[test]
fn private_master_persistence_options_keep_rsync_overwrite_protection() {
    for options in [
        &["-o", "ControlPersist 2"][..],
        &["-o", "ControlPersist=2"],
        &["-oControlPersist=no", "-oControlPersist=60"],
        &["-oControlPersist=60", "-oControlPersist=no"],
    ] {
        let fixture = Fixture::new();
        let root = fixture.0.canonicalize().unwrap();
        fs::write(root.join("upload.txt"), b"new").unwrap();
        let output = upload_command(&fixture, &root, &root, options, "fixture.invalid")
            .args(["upload.txt", "/fixture"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let ssh = captured_args(&fixture, "ssh");
        assert_eq!(&ssh[..2], ["-o", "ControlPersist=no"]);
        assert!(ssh.windows(options.len()).any(|w| w == options));
        assert!(!root.join("scp-argv").exists());
        let args = captured_args(&fixture, "rsync");
        assert!(args.iter().any(|a| a == "--ignore-existing"));
        assert!(args.iter().any(|a| a.contains("ControlPath=")));
    }
}

#[test]
fn scp_upload_reuses_a_separate_ssh_control_socket_option() {
    assert_user_control_upload(&["-p", "2222", "-S", "/tmp/dev.sock"]);
}

#[test]
fn scp_upload_reuses_an_attached_ssh_control_socket_option() {
    assert_user_control_upload(&["-p", "2222", "-S/tmp/dev.sock"]);
}

fn assert_user_control_upload(options: &[&str]) {
    let fixture = Fixture::new();
    let root = fixture.0.canonicalize().unwrap();
    let file = root.join("upload.txt");
    fs::write(&file, "fixture").unwrap();
    let output = upload_command(&fixture, &root, &root, options, "fixture.invalid")
        .args(["upload.txt", "/fixture", "--scp"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let args = captured_args(&fixture, "scp");
    assert_eq!(
        args,
        [
            "-o",
            "Port=2222",
            "-o",
            "ControlPath=/tmp/dev.sock",
            "--",
            file.to_str().unwrap(),
            "fixture.invalid:/fixture"
        ]
    );
    let ssh = fs::read_to_string(root.join("ssh-argv")).unwrap();
    let initial: Vec<_> = ssh
        .split_terminator('\0')
        .take_while(|arg| *arg != "-t")
        .collect();
    assert_eq!(initial, options);
}

fn captured_args(fixture: &Fixture, tool: &str) -> Vec<String> {
    let argv = fs::read_to_string(fixture.0.join(format!("{tool}-argv"))).unwrap();
    argv.split_terminator('\0').map(str::to_owned).collect()
}

fn upload_command(
    fixture: &Fixture,
    cwd: &Path,
    home: &Path,
    options: &[&str],
    host: &str,
) -> Command {
    let root = &fixture.0;
    let bin = root.join("bin");
    for (name, script) in [
        (
            "ssh",
            r#"#!/bin/sh
set -eu
case "$*" in *"command -v rsync >/dev/null 2>&1") exit 0 ;; esac
printf '%s\0' "$@" > "$SSH_CAPTURE"
while [ "$1" != "-R" ]; do shift; done
export TEST_LOCAL_SOCKET="${2#*:}"
shift 3
exec /bin/sh -c "$1"
"#,
        ),
        (
            "scp",
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$CAPTURE_DIR/scp-argv\"\n",
        ),
        (
            "rsync",
            "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\nprintf '%s\\0' \"$@\" > \"$CAPTURE_DIR/rsync-argv\"\n",
        ),
    ] {
        let path = bin.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let state = fixture.0.join("s");
    fs::create_dir(&state).unwrap();
    let cache = serde_json::json!({
        "latest_version": env!("CARGO_PKG_VERSION"),
        "checked_at_unix_secs": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    });
    fs::write(state.join("update-check.json"), cache.to_string()).unwrap();
    let shine = env!("CARGO_BIN_EXE_shine");
    let upload =
        r#"SHINE_SSH_REMOTE_SOCK="$TEST_LOCAL_SOCKET" exec "$SHINE_BIN" local upload "$@""#;
    let path = std::env::join_paths([bin.as_path(), "/usr/bin".as_ref(), "/bin".as_ref()]).unwrap();
    let mut command = Command::new(shine);
    command
        .args(["ssh", "--"])
        .args(options)
        .args([host, "/bin/sh", "-c", upload, "upload"])
        .current_dir(cwd)
        .env("HOME", home)
        .env_remove("SUDO_USER")
        .env("SHINE_CONFIG_DIR", &state)
        .env_remove("SHINE_PRESETS")
        .env("PATH", path)
        .env("SHINE_BIN", shine)
        .env("SHINE_TEST_SCP", bin.join("scp"))
        .env("SHINE_TEST_RSYNC", bin.join("rsync"))
        .env("CAPTURE_DIR", root)
        .env("SSH_CAPTURE", root.join("ssh-argv"))
        .stdin(std::process::Stdio::null());
    command
}

#[test]
fn ssh_cli_preserves_option_order_and_remote_wrapper_boundaries_in_both_modes() {
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    fn decoded_command(encoded: &str) -> String {
        let bytes = BASE64.decode(encoded).unwrap();
        String::from_utf16(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
    for mode in ["posix", "windows"] {
        let fixture = Fixture::new();
        let state = fixture.0.join("s");
        fs::create_dir_all(&state).unwrap();
        fs::write(
            fixture.0.join("shine.config.toml"),
            "schema_version = 2\n[env]\nVALUE = \"O'Connor $HOME ; & literal\"\n",
        )
        .unwrap();
        let ssh = fixture.0.join("bin/ssh");
        fs::write(
            &ssh,
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$ARGV_CAPTURE\"\nexit 17\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let capture = fixture.0.join("argv");
        let options = [
            "-o",
            "ControlMaster=no",
            "-o",
            "ProxyJump=bastion",
            "-p2222",
        ];
        let output = Command::new(env!("CARGO_BIN_EXE_shine"))
            .args([
                "ssh",
                "--remote-shell",
                mode,
                "--with",
                "VALUE=FORWARDED",
                "--",
            ])
            .args(options)
            .args([
                "fixture.invalid",
                "echo",
                "spaced argument",
                "O'Connor",
                "$literal",
            ])
            .current_dir(&fixture.0)
            .env("SHINE_CONFIG_DIR", &state)
            .env_remove("SHINE_PRESETS")
            .env("PATH", fixture.0.join("bin"))
            .env("ARGV_CAPTURE", &capture)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(17), "{output:?}");
        let bytes = fs::read(capture).unwrap();
        let argv = bytes
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| std::str::from_utf8(arg).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(&argv[..options.len()], options);
        assert_eq!(argv[argv.len() - 2], "fixture.invalid");
        let wrapped = argv.last().unwrap();
        if mode == "posix" {
            assert_eq!(argv[options.len()], "-t");
            assert_eq!(argv[options.len() + 1], "-R");
            assert!(wrapped.contains("FORWARDED='O'"));
            assert!(wrapped.contains("spaced argument"));
            assert!(wrapped.contains("$literal"));
            assert!(!argv.iter().any(|arg| arg.starts_with("ControlPath=")));
        } else {
            assert_eq!(&argv[options.len()..argv.len() - 2], ["-oRequestTTY=no"]);
            assert!(!wrapped.contains("O'Connor"));
            let encoded = wrapped.split_once("FromBase64String('").unwrap().1;
            let bootstrap = decoded_command(encoded.split_once('\'').unwrap().0);
            assert!(wrapped.ends_with("; exit $LASTEXITCODE"));
            let payload_encoded = bootstrap
                .split("-EncodedCommand '")
                .nth(1)
                .unwrap()
                .split('\'')
                .next()
                .unwrap();
            let payload = decoded_command(payload_encoded);
            assert!(payload.contains("$env:FORWARDED = 'O''Connor $HOME ; & literal'"));
            assert!(payload.contains("& 'echo' 'spaced argument' 'O''Connor' '$literal'"));
        }
        Fixture::assert_no_sessions(&state);
    }
}

// Exercise the CLI's output/exit boundary, not just the agent protocol.
async fn local_status_response(mode: &str) -> std::process::Output {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("state")).unwrap();
    fs::write(fixture.0.join("state/config.toml"), "schema_version = 2\n").unwrap();
    let socket = fixture.0.join("status.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let control_session = mode == "controls";
    let mode = mode.to_string();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let len = stream.read_u32_le().await.unwrap();
        let mut hello = vec![0; len as usize];
        stream.read_exact(&mut hello).await.unwrap();
        let hello: serde_json::Value = serde_json::from_slice(&hello).unwrap();
        assert_eq!(hello["type"], "Hello");
        if mode != "handshake_timeout" {
            let ack = serde_json::to_vec(&serde_json::json!({
                "type": "HelloAck", "protocol_version": hello["protocol_version"]
            }))
            .unwrap();
            stream.write_u32_le(ack.len() as u32).await.unwrap();
            stream.write_all(&ack).await.unwrap();
            let len = stream.read_u32_le().await.unwrap();
            let mut request = vec![0; len as usize];
            stream.read_exact(&mut request).await.unwrap();
            let request: serde_json::Value = serde_json::from_slice(&request).unwrap();
            assert_eq!(request["type"], "Status");
            assert_eq!(request["token"], "fixture-token");
            if mode != "response_timeout" {
                let response = if mode == "rejected_controls" {
                    serde_json::json!({"type": "Error", "message": "denied\nFORGED=error\r\t\u{1b}\\literal中文"})
                } else if mode == "controls" {
                    serde_json::json!({"type": "StatusResponse", "host": "host\nFORGED=host\r\t\u{1b}\\literal中文", "session_local_dir": "/dir\nFORGED=cwd\r\t\u{1b}\\literal中文"})
                } else if mode == "rejected" {
                    serde_json::json!({"type": "Error", "message": "invalid session token"})
                } else {
                    serde_json::json!({"type": "StatusResponse", "host": "fixture.invalid", "session_local_dir": "/fixture"})
                };
                let response = serde_json::to_vec(&response).unwrap();
                stream.write_u32_le(response.len() as u32).await.unwrap();
                stream.write_all(&response).await.unwrap();
                return;
            }
        }
        // Keep the connection alive until the client times out; EOF is not a timeout.
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    });
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        let session = if control_session {
            "session\nFORGED=id\r\t\u{1b}\\literal中文"
        } else {
            "fixture-session"
        };
        let output = fixture.local_status(session, &socket).await;
        server.await.unwrap();
        assert_eq!(
            fs::read(fixture.0.join("state/config.toml")).unwrap(),
            b"schema_version = 2\n"
        );
        output
    })
    .await
    .expect("local status must finish without a response")
}

fn success_stdout(output: std::process::Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn failure_stderr(output: std::process::Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[tokio::test]
async fn local_status_handshake_timeout_reports_unreachable_with_success() {
    let stdout = success_stdout(local_status_response("handshake_timeout").await);
    assert!(stdout.contains("connection: unreachable"), "{stdout:?}");
    assert!(
        stdout.contains("connection timed out after 5 seconds"),
        "{stdout:?}"
    );
}

#[tokio::test]
async fn local_status_response_timeout_remains_a_command_error() {
    let stderr = failure_stderr(local_status_response("response_timeout").await);
    assert!(
        stderr.contains("response timed out after 5 seconds"),
        "{stderr:?}"
    );
}

#[tokio::test]
async fn local_status_success_and_token_rejection_preserve_output_streams() {
    let stdout = success_stdout(local_status_response("connected").await);
    assert!(stdout.contains("connection: connected"), "{stdout:?}");
    assert!(stdout.contains("host:       fixture.invalid"), "{stdout:?}");
    assert!(stdout.contains("local dir:  /fixture"), "{stdout:?}");
    let stderr = failure_stderr(local_status_response("rejected").await);
    assert!(stderr.contains("invalid session token"), "{stderr:?}");
}

#[tokio::test]
async fn local_status_encodes_fields_without_changing_success_streams() {
    let stdout = success_stdout(local_status_response("controls").await);
    for expected in [
        "session:    session\\nFORGED=id\\r\\t\\u{1b}\\literal中文",
        "host:       host\\nFORGED=host\\r\\t\\u{1b}\\literal中文",
        "local dir:  /dir\\nFORGED=cwd\\r\\t\\u{1b}\\literal中文",
    ] {
        assert!(stdout.contains(expected), "{stdout:?}");
    }
    assert_eq!(stdout.lines().count(), 5, "{stdout:?}");
    assert!(!stdout.contains(['\r', '\t', '\u{1b}']), "{stdout:?}");
}

#[tokio::test]
async fn local_status_encodes_rejection_without_changing_error_streams() {
    let stderr = failure_stderr(local_status_response("rejected_controls").await);
    assert!(
        stderr.contains("denied\\nFORGED=error\\r\\t\\u{1b}\\literal中文"),
        "{stderr:?}"
    );
    assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
}

#[tokio::test]
async fn local_status_unreachable_encodes_session_and_path_preserving_config() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("state")).unwrap();
    fs::write(fixture.0.join("state/config.toml"), "schema_version = 2\n").unwrap();
    let socket = fixture.0.join("missing\nSOCKET\u{1b}");
    let output = fixture
        .local_status("session\nFORGED=id\u{1b}", &socket)
        .await;
    let stdout = success_stdout(output);
    assert!(
        stdout.contains("session:    session\\nFORGED=id\\u{1b}"),
        "{stdout:?}"
    );
    assert!(stdout.contains("connection: unreachable"), "{stdout:?}");
    assert!(stdout.contains("missing\\nSOCKET\\u{1b}"), "{stdout:?}");
    assert_eq!(stdout.lines().count(), 2, "{stdout:?}");
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert_eq!(
        fs::read(fixture.0.join("state/config.toml")).unwrap(),
        b"schema_version = 2\n"
    );
}
