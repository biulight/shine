//! CLI safety regressions. The fake backend is a byte transport, not cryptography.
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::LazyLock,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::path::Path;

const PROBE: &str = r##"
use std::{env,fs,io::{Read,Write},process::Command,time::Duration};
fn barrier() {
 if let Some(ready)=env::var_os("PROBE_READY") {
  fs::write(ready, "ready").unwrap();
  let release=env::var_os("PROBE_RELEASE").unwrap();
  let deadline=std::time::Instant::now()+Duration::from_secs(20);
  while !std::path::Path::new(&release).exists() { assert!(std::time::Instant::now()<deadline); std::thread::sleep(Duration::from_millis(10)); }
 }
}
fn main() {
 let args:Vec<_>=env::args_os().skip(1).collect();
 if let Some(path)=env::var_os("PROBE_RECIPIENTS") {
  let tool=env::current_exe().unwrap();
  let recipients:Vec<_>=args.windows(2).filter(|a| a[0]=="-r" || a[0]=="--recipient").map(|a| a[1].to_str().unwrap()).collect();
  if !recipients.is_empty() {
   writeln!(fs::OpenOptions::new().append(true).create(true).open(path).unwrap(),
            "{} {}",tool.file_stem().unwrap().to_str().unwrap(),recipients.join(",")).unwrap();
  }
 }
 if env::current_exe().unwrap().file_stem().unwrap()=="git" {
  if let Some(dir)=env::var_os("PROBE_GIT_STAGING").map(std::path::PathBuf::from)
   && dir.join("key.enc").is_file()
   && fs::read_dir(dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".shine-cipher-")) {
   barrier();
  }
  std::io::stderr().write_all(env::var("PROBE_GIT_STDERR").unwrap().as_bytes()).unwrap();
  std::io::stdout().write_all(env::var("PROBE_GIT_STDOUT").unwrap().as_bytes()).unwrap();
  std::process::exit(env::var("PROBE_GIT_EXIT").unwrap().parse().unwrap());
 }
 if env::current_exe().unwrap().file_stem().unwrap()=="age" {
  if let Some(log)=env::var_os("PROBE_BACKEND_LOG") {
   let action=if args[0]=="--version" {"version"} else if args[0]=="-d" {"decrypt"} else {"encrypt"};
   writeln!(fs::OpenOptions::new().append(true).create(true).open(log).unwrap(),"age {action}").unwrap();
  }
  if args.iter().any(|a| a=="--version") { println!("1.3.0"); return; }
  if let Some(expected)=env::var_os("PROBE_IDENTITY") {
   if args[0]=="-d" {
    assert_eq!(args.len(),4);
    assert_eq!(args[1],"-i");
    assert_eq!(std::path::Path::new(&args[2]),std::path::Path::new(&expected));
    assert_eq!(fs::read(&args[2]).unwrap(),b"# recipient: age1runtime\nAGE-PLUGIN-PHONE-1RUNTIME\n");
   }
  }
  if let Some(log)=env::var_os("PROBE_AGE_TRANSPORT") {
   let mut log=fs::OpenOptions::new().append(true).create(true).open(log).unwrap();
   let header=b"age-encryption.org/v1\n";
   let generated=b"probe-output\n";
   if args[0]=="-e" || args[0]=="-r" {
    writeln!(log,"encrypt").unwrap();
    std::io::stdout().write_all(header).unwrap();
    std::io::stdout().write_all(generated).unwrap();
    std::io::copy(&mut std::io::stdin(),&mut std::io::stdout()).unwrap();
   } else {
    assert_eq!(args[0],"-d");
    let bytes=fs::read(args.last().unwrap()).unwrap();
    let payload=bytes.strip_prefix(header).unwrap();
    let (action,payload)=if let Some(bytes)=payload.strip_prefix(generated) {
     ("readback",bytes)
    } else if payload.starts_with(b"shine-hybrid-key-v1:") {
     ("unwrap",payload)
    } else {
     ("decrypt",payload)
    };
    writeln!(log,"{action}").unwrap();
    if action=="readback" && env::var_os("PROBE_FAIL_DECRYPT").is_some() {
     eprintln!("phone denied\r\nfake-row\t\x1b[31m");
     std::process::exit(2);
    }
    if env::var_os("PROBE_PAUSE_SOURCE").is_some() { barrier(); }
    std::io::stdout().write_all(payload).unwrap();
   }
   return;
  }
  eprintln!("phone-authorization-prompt");
  if env::var_os("PROBE_FAIL_DECRYPT").is_some() { std::process::exit(2); }
  if fs::read(args.last().unwrap()).unwrap().ends_with(b"empty") { return; }
  std::io::stdout().write_all(&[0,255,10,13,128]).unwrap();
  return;
 }
 if env::current_exe().unwrap().file_stem().unwrap()=="gpg" {
  if args.iter().any(|a| a=="--list-keys") {
   assert!(args.iter().any(|a| a=="--no-options"));
   println!("pub:u:2048:1:0:0:0:::::e:\nfpr:::::::::{}:",args.last().unwrap().to_str().unwrap());
   return;
  }
  if let Some(log)=env::var_os("PROBE_BACKEND_LOG") { fs::write(log,"called").unwrap(); }
  if let Some(path)=env::var_os("PROBE_MUTATE") { fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"\n# changed\n").unwrap(); }
  let decrypt=args.iter().any(|a| a=="--decrypt");
  if decrypt {
   // GnuPG 2.5.18 on Windows rejects verbatim paths even when Rust can open them.
   #[cfg(windows)]
   assert!(!args.last().unwrap().as_encoded_bytes().starts_with(br"\\?\"), "verbatim GPG input");
   if let Some(log)=env::var_os("PROBE_DECRYPT_LOG") {
    writeln!(fs::OpenOptions::new().append(true).open(log).unwrap(), "decrypt").unwrap();
   }
  }
  if decrypt != env::var_os("PROBE_WAIT_ENCRYPT").is_some() {
   barrier();
  }
  if decrypt {
   if env::var_os("PROBE_FAIL_DECRYPT").is_some() { eprintln!("must-not-leak-plaintext"); std::process::exit(2); }
   if let Some(path)=env::var_os("PROBE_FAIL_SECOND") {
    if std::path::Path::new(&path).exists() { std::process::exit(2); }
    fs::write(path,"first").unwrap();
   }
   let bytes=fs::read(args.last().unwrap()).unwrap();
   std::io::stdout().write_all(&bytes[19..]).unwrap();
  } else {
   let mut input=Vec::new();std::io::stdin().read_to_end(&mut input).unwrap();
   if env::var_os("PROBE_EMPTY_ENCRYPT").is_some() { return; }
   let mut output=vec![0xc1,10,3,0,0,0,0,0,0,0,0,1,0xd2,0xff];
   output.extend_from_slice(&((input.len()+1) as u32).to_be_bytes()); output.push(1);output.extend(input);
   std::io::stdout().write_all(&output).unwrap();
  }
  return;
 }
 match args[0].to_str().unwrap() {
  "check-aliases" => {
   assert_eq!(env::var("ONE").unwrap(), "alias-test-value");
   assert_eq!(env::var("TWO").unwrap(), "alias-test-value");
  }
  "read-alias" => {
   fs::write("child-started", "started").unwrap();
   println!("{}", env::var("TEST_ALIAS").unwrap());
  }
  "check" => { assert_eq!(fs::read(".signing/key").unwrap(), [0,255,10,13,128]); assert!(fs::read("other/password").unwrap().is_empty()); }
  "output" => { std::io::stdout().write_all(&[0,255,10,13,128]).unwrap(); }
  "remove" => { fs::remove_file(".signing/key").unwrap(); }
  "remove-parent" => { fs::remove_dir_all(".signing").unwrap(); }
  "replace-directory" => { fs::remove_file(".signing/key").unwrap(); fs::create_dir(".signing/key").unwrap(); }
  #[cfg(unix)]
  "replace-dangling-link" => { fs::remove_file(".signing/key").unwrap(); std::os::unix::fs::symlink("missing", ".signing/key").unwrap(); }
  "replace" => { fs::remove_file(".signing/key").unwrap(); fs::write(".signing/key","replacement").unwrap(); }
  #[cfg(unix)]
  "unreadable" => { use std::os::unix::fs::PermissionsExt; fs::set_permissions(".signing/key", fs::Permissions::from_mode(0)).unwrap(); }
  #[cfg(unix)]
  "replace-unreadable" => { use std::os::unix::fs::PermissionsExt; fs::remove_file(".signing/key").unwrap(); fs::write(".signing/key","replacement").unwrap(); fs::set_permissions(".signing/key", fs::Permissions::from_mode(0)).unwrap(); }
  "wait" => {
   let child=Command::new(env::current_exe().unwrap()).arg("descendant").stdin(std::process::Stdio::null()).spawn().unwrap();
   fs::write("ready",child.id().to_string()).unwrap();
   loop { std::thread::sleep(Duration::from_millis(20)); }
  }
  "descendant" => { loop { std::thread::sleep(Duration::from_millis(20)); } }
  _ => panic!("unexpected probe mode"),
 }
 if let Some(code)=env::var_os("PROBE_EXIT") { std::process::exit(code.to_str().unwrap().parse().unwrap()); }
}
"##;

struct Probe(PathBuf);
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
static PROBE_BINARY: LazyLock<Probe> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("shine-file-probe-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("probe.rs"), PROBE).unwrap();
    let output = Command::new("rustc")
        .arg("--edition=2024")
        .arg(dir.join("probe.rs"))
        .arg("-o")
        .arg(dir.join(exe("probe")))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::copy(dir.join(exe("probe")), dir.join(exe("gpg"))).unwrap();
    fs::copy(dir.join(exe("probe")), dir.join(exe("age"))).unwrap();
    fs::copy(dir.join(exe("probe")), dir.join(exe("age-plugin-phone"))).unwrap();
    Probe(dir)
});
fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
struct Fixture {
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("shine-file-groups-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("state")).unwrap();
        fs::write(root.join("state/config.toml"), "schema_version=3\n").unwrap();
        fs::write(root.join("shine.workspace.toml"), "version=3\n[env]\ndefault_mode='test'\nmodes=['test','prod']\n[env.encryption]\nbackend='gpg'\ngpg_recipients=['test']\n[[file_groups.signing.files]]\nsource='.secrets/{mode}/key.enc'\ntarget='.signing/key'\n[[file_groups.account.files]]\nsource='.secrets/{mode}/password.enc'\ntarget='other/password'\n").unwrap();
        fs::create_dir(root.join(".signing")).unwrap();
        fs::create_dir(root.join("other")).unwrap();
        fs::write(root.join(".signing/key"), [0, 255, 10, 13, 128]).unwrap();
        fs::write(root.join("other/password"), []).unwrap();
        Self { root }
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_shine"));
        cmd.current_dir(&self.root)
            .env("SHINE_CONFIG_DIR", self.root.join("state"))
            .env_remove("PROBE_MUTATE")
            .env_remove("PROBE_FAIL_SECOND")
            .env_remove("PROBE_BACKEND_LOG")
            .env_remove("PROBE_IDENTITY")
            .env_remove("PROBE_AGE_TRANSPORT")
            .env_remove("PROBE_DECRYPT_LOG")
            .env_remove("PROBE_RECIPIENTS")
            .env_remove("PROBE_READY")
            .env_remove("PROBE_WAIT_ENCRYPT")
            .env_remove("PROBE_PAUSE_SOURCE")
            .env_remove("PROBE_EMPTY_ENCRYPT")
            .env_remove("PROBE_GIT_STAGING")
            .env(
                "PATH",
                std::env::join_paths(std::iter::once(PROBE_BINARY.0.clone()).chain(
                    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
                ))
                .unwrap(),
            );
        cmd
    }
    fn seal(&self, extra: &[&str]) -> Output {
        self.seal_command().args(extra).output().unwrap()
    }
    fn seal_command(&self) -> Command {
        let mut cmd = self.command();
        cmd.args([
            "env",
            "secret",
            "seal",
            "--file-group",
            "signing",
            "--file-group",
            "account",
        ]);
        cmd
    }
    fn run(&self, mode: &str) -> Command {
        let mut cmd = self.command();
        cmd.args([
            "env",
            "run",
            "--file-group",
            "signing",
            "--file-group",
            "account",
            "--",
        ])
        .arg(PROBE_BINARY.0.join(exe("probe")))
        .arg(mode);
        cmd
    }
    #[track_caller]
    fn run_with_exit_code(&self, mode: &str, code: i32) -> Output {
        let output = self
            .run(mode)
            .env("PROBE_EXIT", code.to_string())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{mode}: {output:?}");
        output
    }
    fn export_groups(&self, mode: &str, groups: &[&str]) -> Command {
        let mut cmd = self.command();
        cmd.args([
            "env",
            "workspace",
            "export",
            "--format",
            "files",
            "--mode",
            mode,
        ]);
        for group in groups {
            cmd.args(["--file-group", group]);
        }
        cmd
    }
    fn export(&self) -> Command {
        self.export_groups("test", &["signing", "account"])
    }
    fn blocked_export(&self) -> Child {
        self.blocked(self.export())
    }
    fn blocked(&self, mut cmd: Command) -> Child {
        cmd.env("PROBE_READY", self.root.join("export-ready"))
            .env("PROBE_RELEASE", self.root.join("export-release"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
    fn await_export(&self, child: &mut Child) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.root.join("export-ready").exists() {
            if let Some(status) = child.try_wait().unwrap() {
                let stderr = std::io::read_to_string(child.stderr.take().unwrap()).unwrap();
                panic!("command exited before backend barrier: {status} {stderr}");
            }
            assert!(
                Instant::now() < deadline,
                "export never reached backend barrier"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn release_export(&self) {
        fs::write(self.root.join("export-release"), "go").unwrap();
    }
    fn during_seal(&self, mut cmd: Command, encrypt: bool, edit: impl FnOnce()) -> Output {
        if encrypt {
            cmd.env("PROBE_WAIT_ENCRYPT", "1");
        }
        let mut child = self.blocked(cmd);
        self.await_export(&mut child);
        edit();
        self.release_export();
        child.wait_with_output().unwrap()
    }
    fn sealed() -> Self {
        let fixture = Self::new();
        fixture.prepare();
        fixture
    }

    #[track_caller]
    fn assert_exported_files(&self) {
        assert_eq!(
            fs::read(self.root.join(".signing/key")).unwrap(),
            [0, 255, 10, 13, 128]
        );
        assert!(
            fs::read(self.root.join("other/password"))
                .unwrap()
                .is_empty()
        );
    }

    #[track_caller]
    fn assert_plaintext_dirs_absent(&self) {
        for name in [".signing", "other"] {
            assert!(!self.root.join(name).exists(), "{name} should be absent");
        }
    }

    #[cfg(unix)]
    #[track_caller]
    fn assert_mode(&self, relative: &str, expected: u32) {
        use std::os::unix::fs::PermissionsExt;
        let actual = fs::metadata(self.root.join(relative))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(actual, expected, "{relative}");
    }

    fn configure_phone_identity(&self) -> PathBuf {
        let identity = self.root.join("identity.txt");
        fs::write(&identity, "AGE-PLUGIN-PHONE-1EXAMPLE\n").unwrap();
        let mut config: toml::Table = toml::from_str("schema_version=3").unwrap();
        config.insert(
            "age_identity".into(),
            identity.to_string_lossy().as_ref().into(),
        );
        fs::write(
            self.root.join("state/config.toml"),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        identity
    }

    fn runtime_identity(&self) -> PathBuf {
        let path = self.root.join("state/age/identity.txt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "# recipient: age1runtime\nAGE-PLUGIN-PHONE-1RUNTIME\n",
        )
        .unwrap();
        fs::create_dir_all(self.root.join("age")).unwrap();
        fs::write(self.root.join("age/identity.txt"), "cwd decoy").unwrap();
        path
    }

    fn prepare(&self) {
        good(self.seal(&["--remove-plaintext"]));
        fs::remove_dir(self.root.join(".signing")).unwrap();
        fs::remove_dir(self.root.join("other")).unwrap();
    }
}
#[cfg(unix)]
#[test]
fn f06_file_group_seal_checks_declared_temp_before_locks_and_publication() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    good(f.seal(&[]));
    let cipher = f.root.join(".secrets/test/key.enc");
    let old = fs::read(&cipher).unwrap();
    let plain = f.root.join(".signing/key");
    fs::write(&plain, b"updated").unwrap();
    let mirror = f.root.join("state/overlay");
    let safe = f.root.join("state/temp");
    let alias = f.root.join("alias");
    let log = f.root.join("called");
    fs::create_dir(&mirror).unwrap();
    fs::create_dir(&safe).unwrap();
    symlink(&safe, mirror.join("outside")).unwrap();
    let command = |temp: &Path| {
        let mut cmd = f.seal_command();
        cmd.arg("--remove-plaintext")
            .env("TMPDIR", temp)
            .env("PROBE_BACKEND_LOG", &log);
        cmd
    };
    for temp in [mirror.join("../temp"), mirror.join("outside")] {
        let out = command(&temp).output().unwrap();
        assert!(
            !log.exists() && fs::read(&cipher).unwrap() == old,
            "backend={}, replaced={}, {out:?}",
            log.exists(),
            fs::read(&cipher).unwrap() != old
        );
        error(out, "read-only");
        assert_eq!(fs::read_dir(&safe).unwrap().count(), 0);
        assert_eq!(fs::read(&plain).unwrap(), b"updated");
    }
    symlink(&safe, &alias).unwrap();
    let out = f.during_seal(command(&alias), true, || {
        fs::remove_file(&alias).unwrap();
        symlink(&mirror, &alias).unwrap();
    });
    assert!(log.exists());
    error(out, "read-only");
    assert_eq!(fs::read(&cipher).unwrap(), old);
    assert_eq!(fs::read(&plain).unwrap(), b"updated");
    fs::remove_file(&alias).unwrap();
    symlink(&safe, &alias).unwrap();
    good(command(&alias).output().unwrap());
    assert!(!plain.exists());
    assert_ne!(fs::read(&cipher).unwrap(), old);
}

#[test]
fn workspace_mirror_preflight_covers_file_group_writes_and_lock_directory() {
    for (action, from, to) in [
        ("export", "other/password", "state/overlay/new/password"),
        ("run", ".signing/key", "state/overlay/new/key"),
        (
            "seal",
            ".secrets/{mode}/password.enc",
            "state/overlay/password.enc",
        ),
        ("remove", "other/password", "state/overlay/password"),
        ("locks", "unused", "unused"),
    ] {
        let f = if matches!(action, "seal" | "remove") {
            Fixture::new()
        } else {
            Fixture::sealed()
        };
        let workspace = f.root.join("shine.workspace.toml");
        let mirror = f.root.join("state/overlay");
        fs::create_dir(&mirror).unwrap();
        fs::write(
            &workspace,
            fs::read_to_string(&workspace).unwrap().replace(from, to),
        )
        .unwrap();
        if action == "remove" {
            fs::rename(f.root.join(from), f.root.join(to)).unwrap();
        }
        let temp = if action == "locks" {
            mirror.clone()
        } else {
            f.root.join("locks")
        };
        fs::create_dir_all(&temp).unwrap();
        let mut command = match action {
            "run" => f.run("check"),
            "seal" | "remove" => {
                let mut cmd = f.command();
                cmd.args([
                    "env",
                    "secret",
                    "seal",
                    "--file-group",
                    "signing",
                    "--file-group",
                    "account",
                    "--remove-plaintext",
                ]);
                cmd
            }
            _ => f.export(),
        };
        let log = f.root.join("backend");
        let out = command
            .env("PROBE_BACKEND_LOG", &log)
            .env("TMPDIR", &temp)
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("read-only"),
            "{action}: {out:?}"
        );
        assert!(!log.exists());
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 0);
        assert_eq!(
            fs::read_dir(&mirror).unwrap().count(),
            usize::from(action == "remove")
        );
        if action == "remove" {
            assert!(f.root.join(to).is_file());
            // The same input can be read when no plaintext deletion is requested.
            good(f.seal(&[]));
            assert!(f.root.join(to).is_file());
            assert!(f.root.join(".secrets/test/password.enc").is_file());
        }
    }
}

fn good(output: Output) {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
fn error(output: Output, expected: &str) {
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(expected),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn env_run_decrypts_one_source_once_per_command_for_multiple_aliases() {
    let f = Fixture::new();
    fs::write(
        f.root.join("state/config.toml"),
        "schema_version=3\n[env]\nSOURCE='alias-test-value'\nDEMO='plaintext-shadow'\n",
    )
    .unwrap();
    good(
        f.command()
            .args([
                "env",
                "secret",
                "encrypt",
                "--from",
                "SOURCE",
                "--set",
                "DEMO_SECRET",
                "--global",
                "-r",
                "test",
            ])
            .output()
            .unwrap(),
    );
    let log = f.root.join("decrypt.log");
    fs::write(&log, "").unwrap();
    for invocation in 1..=2 {
        good(
            f.command()
                .args([
                    "env",
                    "run",
                    "--no-workspace",
                    "--with",
                    "DEMO=ONE",
                    "--with",
                    "DEMO=TWO",
                    "--",
                ])
                .arg(PROBE_BINARY.0.join(exe("probe")))
                .arg("check-aliases")
                .env_remove("ONE")
                .env_remove("TWO")
                .env("PROBE_DECRYPT_LOG", &log)
                .output()
                .unwrap(),
        );
        assert_eq!(
            fs::read_to_string(&log).unwrap().lines().count(),
            invocation
        );
    }
}

#[test]
fn file_group_run_validates_all_with_mappings_before_decryption() {
    let f = Fixture::new();
    fs::write(f.root.join("other/password"), "alias-test-value").unwrap();
    f.prepare();
    let cipher = fs::read_to_string(f.root.join(".secrets/test/password.enc")).unwrap();
    fs::write(
        f.root.join("state/config.toml"),
        format!(
            "schema_version=3\n[env]\nTOKEN_SECRET='{}'\nTOKEN='plaintext-shadow'\nOTHER='other'\n",
            cipher.trim()
        ),
    )
    .unwrap();

    let log = f.root.join("decrypt.log");
    fs::write(&log, "").unwrap();
    let child = f.root.join("child-started");
    let run = |extra: &[&str], dry_run: bool| {
        let mut cmd = f.command();
        cmd.args([
            "env",
            "run",
            "--file-group",
            "signing",
            "--with",
            "TOKEN=TEST_ALIAS",
        ])
        .args(extra)
        .env("PROBE_DECRYPT_LOG", &log)
        .env_remove("TEST_ALIAS");
        if dry_run {
            cmd.arg("--dry-run");
        }
        cmd.arg("--")
            .arg(PROBE_BINARY.0.join(exe("probe")))
            .arg("read-alias")
            .output()
            .unwrap()
    };
    for (spec, expected) in [
        ("BAD-KEY", "invalid environment variable name"),
        ("OTHER=TEST_ALIAS", "duplicate target variable"),
        ("MISSING", "MISSING_SECRET or MISSING is not set"),
    ] {
        for dry_run in [true, false] {
            error(run(&["--with", spec], dry_run), expected);
            assert_eq!(fs::read(&log).unwrap(), b"", "{spec}, dry_run={dry_run}");
            assert!(!child.exists());
        }
    }
    good(run(&[], true));
    assert_eq!(fs::read(&log).unwrap(), b"");
    assert!(!child.exists());

    let output = run(&[], false);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "alias-test-value"
    );
    good(output);
    assert!(child.exists());
    assert_eq!(fs::read_to_string(log).unwrap().lines().count(), 2);
    f.assert_plaintext_dirs_absent();
}

#[cfg(unix)]
#[test]
fn file_groups_clean_unreadable_owned_plaintext_before_propagating_child_status() {
    for code in [0, 42] {
        let f = Fixture::sealed();
        f.run_with_exit_code("unreadable", code);
        assert!(!f.root.join(".signing/key").exists());
        f.assert_plaintext_dirs_absent();
    }
    // Permission-independent inspection must still preserve a substituted file.
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::sealed();
    error(
        f.run("replace-unreadable").output().unwrap(),
        "plaintext target was replaced",
    );
    let path = f.root.join(".signing/key");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"replacement");
}

#[test]
fn f14_file_group_and_workspace_review_precedes_even_an_earlier_gpg_file() {
    use base64::Engine;
    let f = Fixture::sealed();
    let log = f.root.join("calls");
    fs::write(
        f.root.join("state/config.toml"),
        "schema_version=3\nage_identity='identity.txt'\n",
    )
    .unwrap();
    let check = |mut cmd: Command| {
        let output = cmd.env("PROBE_BACKEND_LOG", &log).output().unwrap();
        error(output, "absolute user path");
        assert!(!log.exists());
        f.assert_plaintext_dirs_absent();
    };
    let workspace = f.root.join("shine.workspace.toml");
    let original = fs::read_to_string(&workspace).unwrap();
    fs::write(
        &workspace,
        original.replace("[env]\n", "[env]\nfiles=['values.toml']\n"),
    )
    .unwrap();
    fs::write(
        f.root.join("values.toml"),
        "version=1\n[secret]\nTOKEN=true\n[payload]\ndata='age:YQ=='\n",
    )
    .unwrap();
    check(f.run("output"));
    fs::write(workspace, original).unwrap();
    let cipher = format!(
        "age:{}",
        base64::engine::general_purpose::STANDARD.encode(b"age-encryption.org/v1\nfixture")
    );
    fs::write(f.root.join(".secrets/test/password.enc"), cipher).unwrap();
    check(f.run("output"));
    check(f.export());
}

#[test]
fn file_groups_age_keeps_phone_authorization_interactive_and_stdout_binary() {
    use base64::Engine;
    let f = Fixture::sealed();
    let identity = f.configure_phone_identity();
    let cipher = format!(
        "age:{}",
        base64::engine::general_purpose::STANDARD.encode(b"age-encryption.org/v1\nfixture")
    );
    for name in ["key", "password"] {
        fs::write(f.root.join(format!(".secrets/test/{name}.enc")), &cipher).unwrap();
    }
    for (transport, messages, visible) in [
        ("qr", "0", true),
        ("adb", "0", false),
        ("adb", "true", true),
        ("auto", "0", !cfg!(windows)),
    ] {
        let output = f
            .run("output")
            .env("AGE_PLUGIN_PHONE_TRANSPORT", transport)
            .env("AGE_PLUGIN_PHONE_MESSAGES", messages)
            .output()
            .unwrap();
        assert_eq!(output.stdout, [0, 255, 10, 13, 128]);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("phone-authorization-prompt"),
            visible,
            "transport={transport}, messages={messages}"
        );
        good(output);
        assert!(!f.root.join(".signing").exists());
    }
    // Ordinary backend diagnostics remain suppressed, including on failure.
    fs::write(&identity, "AGE-SECRET-KEY-EXAMPLE\n").unwrap();
    let output = f
        .run("output")
        .env("AGE_PLUGIN_PHONE_TRANSPORT", "qr")
        .env("PROBE_FAIL_DECRYPT", "1")
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("phone-authorization-prompt"));
    assert!(output.stdout.is_empty());
    error(output, "file decryption failed");
    assert!(!f.root.join(".signing").exists());
}

#[test]
fn file_groups_seal_and_run_binary_empty_multiple_modes_and_exit_codes() {
    let f = Fixture::new();
    good(f.seal(&[]));
    assert!(f.root.join(".signing/key").exists());
    // Updating existing ciphertext must also work while snapshots protect the inputs.
    good(f.seal(&[]));
    good(f.seal(&["--mode", "prod"]));
    assert!(f.root.join(".secrets/prod/key.enc").exists());
    f.prepare();
    good(f.run("check").output().unwrap());
    f.assert_plaintext_dirs_absent();
    f.run_with_exit_code("check", 23);
    assert!(!f.root.join(".signing/key").exists());
    let out = f
        .command()
        .args([
            "env",
            "run",
            "--file-group",
            "signing",
            "--",
            "shine-no-such-file-command",
        ])
        .output()
        .unwrap();
    error(out, "starting file-group command");
    assert!(!f.root.join(".signing/key").exists());
}

#[test]
fn file_groups_preview_never_calls_backend_or_command() {
    let f = Fixture::new();
    let log = f.root.join("backend-log");
    good(
        f.command()
            .env("PROBE_BACKEND_LOG", &log)
            .args([
                "env",
                "secret",
                "seal",
                "--file-group",
                "signing",
                "--dry-run",
            ])
            .output()
            .unwrap(),
    );
    assert!(!log.exists());
    assert!(!f.root.join(".secrets").exists());
    let untouched_state = f.root.join("uninitialized-state");
    good(
        f.command()
            .env("SHINE_CONFIG_DIR", &untouched_state)
            .args([
                "env",
                "secret",
                "seal",
                "--file-group",
                "signing",
                "--dry-run",
            ])
            .output()
            .unwrap(),
    );
    assert!(!untouched_state.exists());
    f.prepare();
    good(
        f.command()
            .env("PROBE_BACKEND_LOG", &log)
            .args([
                "env",
                "run",
                "--file-group",
                "signing",
                "--dry-run",
                "--",
                "nonexistent-command",
            ])
            .output()
            .unwrap(),
    );
    assert!(!log.exists());
    assert!(!f.root.join(".signing").exists());
}

#[test]
fn file_group_previews_escape_paths_without_changing_io_or_streams() {
    for target in [
        ".signing/key with space.bin",
        ".signing/it's.bin",
        #[cfg(unix)]
        ".signing/key\nnext\t.bin",
    ] {
        let mut f = Fixture::new();
        let root = f.root.with_extension(if cfg!(unix) {
            "display\nFORGED=path\r\t\u{1b}中文"
        } else {
            "display中文"
        });
        fs::rename(&f.root, &root).unwrap();
        f.root = root;
        let source = ".secrets/test/key with space.enc";
        let workspace = f.root.join("shine.workspace.toml");
        fs::write(&workspace, format!("version=3\n[env]\ndefault_mode='test'\nmodes=['test']\n[env.encryption]\nbackend='gpg'\ngpg_recipients=['test']\n[[file_groups.signing.files]]\nsource={source:?}\ntarget={target:?}\n")).unwrap();
        let bytes = [0, 255, 10, 13, 128];
        fs::write(f.root.join(target), bytes).unwrap();
        let config = fs::read(f.root.join("state/config.toml")).unwrap();
        let workspace_bytes = fs::read(&workspace).unwrap();
        let root = fs::canonicalize(&f.root).unwrap();
        let from = format!("{:?}", root.join(source).to_string_lossy());
        let to = format!("{:?}", root.join(target).to_string_lossy());
        let log = f.root.join("backend-log");
        let seal = f
            .command()
            .env("PROBE_BACKEND_LOG", &log)
            .args([
                "env",
                "secret",
                "seal",
                "--file-group",
                "signing",
                "--dry-run",
            ])
            .output()
            .unwrap();
        assert!(seal.status.success(), "{seal:?}");
        let text = String::from_utf8(seal.stdout).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            [
                "File groups for mode test (metadata only)",
                &format!("Would seal {to} -> {from}")
            ]
        );
        assert!(seal.stderr.is_empty());
        assert!(!log.exists());
        assert!(!f.root.join(source).exists());
        assert_eq!(fs::read(f.root.join(target)).unwrap(), bytes);
        let sealed = f
            .command()
            .args([
                "env",
                "secret",
                "seal",
                "--file-group",
                "signing",
                "--remove-plaintext",
            ])
            .output()
            .unwrap();
        assert!(sealed.status.success(), "{sealed:?}");
        let text = String::from_utf8(sealed.stdout).unwrap();
        assert_eq!(text.lines().count(), 4, "{text:?}");
        assert!(text.lines().nth(2).unwrap().starts_with("Sealed "));
        assert!(
            text.lines()
                .last()
                .unwrap()
                .starts_with("Removed plaintext ")
        );
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!f.root.join(target).exists());
        for (args, verb) in [
            (
                vec![
                    "env",
                    "run",
                    "--file-group",
                    "signing",
                    "--dry-run",
                    "--",
                    "nonexistent-command",
                ],
                "decrypt temporarily",
            ),
            (
                vec![
                    "env",
                    "workspace",
                    "export",
                    "--format",
                    "files",
                    "--mode",
                    "test",
                    "--file-group",
                    "signing",
                    "--dry-run",
                ],
                "export plaintext",
            ),
        ] {
            let preview = f
                .command()
                .env("PROBE_BACKEND_LOG", &log)
                .args(args)
                .output()
                .unwrap();
            assert!(preview.status.success(), "{preview:?}");
            assert_eq!(
                String::from_utf8(preview.stdout)
                    .unwrap()
                    .lines()
                    .collect::<Vec<_>>(),
                [
                    "File groups for mode test (metadata only)",
                    &format!("Would {verb} {from} -> {to}")
                ]
            );
            assert!(preview.stderr.is_empty());
            assert!(!log.exists());
            assert!(!f.root.join(target).exists());
        }
        let run = f
            .command()
            .args(["env", "run", "--file-group", "signing", "--"])
            .arg(PROBE_BINARY.0.join(exe("probe")))
            .arg("output")
            .env("PROBE_EXIT", "42")
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(42), "{run:?}");
        assert_eq!(run.stdout, bytes);
        assert!(
            String::from_utf8_lossy(&run.stderr)
                .lines()
                .any(|line| line == format!("Would decrypt temporarily {from} -> {to}"))
        );
        assert!(!f.root.join(target).exists());
        let exported = f.export_groups("test", &["signing"]).output().unwrap();
        assert!(exported.status.success(), "{exported:?}");
        let text = String::from_utf8(exported.stdout).unwrap();
        assert_eq!(text.lines().count(), 2, "{text:?}");
        assert!(text.lines().next().unwrap().starts_with("Exported "));
        assert_eq!(text.lines().last(), Some("Exported 1 files for mode test"));
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(
            String::from_utf8(exported.stderr)
                .unwrap()
                .contains(&format!("Would export plaintext {from} -> {to}"))
        );
        assert_eq!(fs::read(f.root.join(target)).unwrap(), bytes);
        assert_eq!(fs::read(f.root.join("state/config.toml")).unwrap(), config);
        assert_eq!(fs::read(&workspace).unwrap(), workspace_bytes);
    }
}

#[test]
fn file_groups_verification_and_decryption_failures_preserve_plaintext() {
    let f = Fixture::new();
    let out = f
        .command()
        .env("PROBE_FAIL_DECRYPT", "1")
        .args([
            "env",
            "secret",
            "seal",
            "--file-group",
            "signing",
            "--file-group",
            "account",
            "--remove-plaintext",
        ])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("must-not-leak-plaintext"));
    error(out, "verification failed");
    assert!(f.root.join(".signing/key").exists());
    assert!(f.root.join("other/password").exists());
    f.prepare();
    error(
        f.run("check")
            .env("PROBE_FAIL_DECRYPT", "1")
            .output()
            .unwrap(),
        "file decryption failed",
    );
    assert!(!f.root.join(".signing").exists());
}

#[test]
fn file_groups_accept_targets_removed_by_child_and_keep_exit_status() {
    for mode in ["remove", "remove-parent"] {
        for code in [0, 42] {
            let f = Fixture::sealed();
            let output = f.run_with_exit_code(mode, code);
            assert!(!String::from_utf8_lossy(&output.stderr).contains("cleanup failed"));
            assert!(!f.root.join(".signing").exists());
            // A child-removed target must not prevent cleanup of another mapping.
            assert!(!f.root.join("other").exists());
        }
    }
}

#[test]
fn file_groups_preserve_replacement_directories_during_cleanup() {
    let f = Fixture::sealed();
    error(f.run("replace-directory").output().unwrap(), "cleanup");
    assert!(f.root.join(".signing/key").is_dir());
    assert!(!f.root.join("other").exists());
}

#[cfg(unix)]
#[test]
fn file_groups_preserve_dangling_replacement_links_during_cleanup() {
    let f = Fixture::sealed();
    error(f.run("replace-dangling-link").output().unwrap(), "cleanup");
    assert!(
        fs::symlink_metadata(f.root.join(".signing/key"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!f.root.join(".signing/missing").exists());
    assert!(!f.root.join("other").exists());
}

#[test]
fn file_groups_refuse_existing_targets_and_preserve_replacements() {
    let f = Fixture::sealed();
    fs::create_dir(f.root.join(".signing")).unwrap();
    fs::write(f.root.join(".signing/key"), "existing").unwrap();
    error(f.run("check").output().unwrap(), "already exists");
    assert_eq!(fs::read(f.root.join(".signing/key")).unwrap(), b"existing");
    fs::remove_file(f.root.join(".signing/key")).unwrap();
    error(f.run("replace").output().unwrap(), "cleanup");
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        b"replacement"
    );
    assert!(!f.root.join("other").exists());
}

fn assert_workspace_alias_rejected(workspace: Option<&str>, alias: &str) {
    for (field, mapped_path) in [
        ("source", ".secrets/{mode}/key.enc"),
        ("target", ".signing/key"),
    ] {
        let f = Fixture::new();
        let default_path = f.root.join("shine.workspace.toml");
        let path = f.root.join(workspace.unwrap_or("shine.workspace.toml"));
        let contents = fs::read_to_string(&default_path).unwrap().replace(
            &format!("{field}='{mapped_path}'"),
            &format!("{field}='{alias}'"),
        );
        fs::write(&path, &contents).unwrap();
        let log = f.root.join("backend-called");
        for dry_run in [false, true] {
            let mut seal = f.command();
            seal.args([
                "env",
                "secret",
                "seal",
                "--file-group",
                "signing",
                "--remove-plaintext",
            ]);
            for mut command in [seal, f.export()] {
                if workspace.is_some() {
                    command.arg("--workspace").arg(&path);
                }
                if dry_run {
                    command.arg("--dry-run");
                }
                error(
                    command.env("PROBE_BACKEND_LOG", &log).output().unwrap(),
                    "mapping overlaps workspace file",
                );
                assert_eq!(fs::read_to_string(&path).unwrap(), contents);
                assert!(!log.exists());
                assert!(!f.root.join(".secrets").exists());
            }
        }
    }
}

#[test]
fn file_groups_reject_workspace_case_aliases_before_backend_or_deletion() {
    assert_workspace_alias_rejected(None, "SHINE.WORKSPACE.TOML");
}

#[test]
fn file_groups_reject_unicode_workspace_aliases_before_backend_or_deletion() {
    for (name, alias) in [
        ("unicode-\u{e9}.toml", "unicode-e\u{301}.toml"),
        ("unicode-e\u{301}.toml", "unicode-\u{e9}.toml"),
    ] {
        assert_workspace_alias_rejected(Some(name), alias);
    }
}

#[test]
fn file_groups_reject_unsafe_paths_modes_versions_and_missing_groups() {
    for (from, to, expected) in [
        ("target='.signing/key'", "target='../outside'", "relative"),
        ("target='.signing/key'", "target='/outside'", "relative"),
        (
            "target='other/password'",
            "target='.signing/key'",
            "overlap",
        ),
        (
            "source='.secrets/{mode}/key.enc'",
            "source='.signing/key'",
            "overlap",
        ),
        ("version=3", "version=2", "file_groups requires"),
    ] {
        let f = Fixture::new();
        let path = f.root.join("shine.workspace.toml");
        fs::write(&path, fs::read_to_string(&path).unwrap().replace(from, to)).unwrap();
        error(f.seal(&[]), expected);
        error(f.export().output().unwrap(), expected);
    }
    let f = Fixture::new();
    error(f.seal(&["--mode", "unknown"]), "undeclared");
    error(f.seal(&["--file-group", "missing"]), "unknown file group");
    error(
        f.command()
            .args(["env", "run", "--", "true"])
            .output()
            .unwrap(),
        "requires --file-group",
    );
    error(
        f.seal(&["--file-group", "signing", "--no-such-option"]),
        "unexpected argument",
    );
}

#[test]
fn file_groups_require_git_ignored_untracked_plaintext() {
    let f = Fixture::new();
    fixture_git(&f.root, &["init"]);
    error(f.seal(&[]), "must be ignored");
    fs::write(f.root.join(".gitignore"), ".signing/\nother/\n").unwrap();
    good(f.seal(&[]));
    fixture_git(&f.root, &["add", "--force", ".signing/key"]);
    error(f.seal(&[]), "is tracked");
}

fn fixture_git(root: &std::path::Path, args: &[&str]) {
    let mut command = Command::new("git");
    command.current_dir(root).args(args);
    for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(key);
    }
    good(command.output().unwrap());
}

#[test]
fn file_groups_reject_tracked_case_and_unicode_aliases_before_decryption() {
    for (tracked, target) in [
        (".signing/KEY", ".signing/key"),
        (".SIGNING/key", ".signing/key"),
        (".signing/k\u{e9}y", ".signing/ke\u{301}y"),
        (".signing/ke\u{301}y", ".signing/k\u{e9}y"),
    ] {
        let f = Fixture::sealed();
        fixture_git(&f.root, &["init"]);
        // Keep the exact Unicode spelling in the index on macOS too.
        fixture_git(&f.root, &["config", "core.precomposeunicode", "false"]);
        fs::write(f.root.join(".gitignore"), ".signing/\nother/\n").unwrap();
        fs::create_dir_all(f.root.join(tracked).parent().unwrap()).unwrap();
        fs::write(f.root.join(tracked), b"tracked fixture").unwrap();
        fixture_git(&f.root, &["add", "--force", "--", tracked]);
        fs::remove_file(f.root.join(tracked)).unwrap();
        // Existing parents exercise Git commands launched below the repository root.
        fs::create_dir_all(f.root.join(target).parent().unwrap()).unwrap();
        let workspace = f.root.join("shine.workspace.toml");
        fs::write(
            &workspace,
            fs::read_to_string(&workspace)
                .unwrap()
                .replace("target='.signing/key'", &format!("target='{target}'")),
        )
        .unwrap();
        let log = f.root.join("backend-log");
        for dry_run in [false, true] {
            let mut command = f.command();
            command.args(["env", "run", "--file-group", "signing"]);
            if dry_run {
                command.arg("--dry-run");
            }
            error(
                command
                    .args(["--", "unused-command"])
                    .env("PROBE_BACKEND_LOG", &log)
                    .output()
                    .unwrap(),
                "is tracked",
            );
            let mut export = f.export();
            if dry_run {
                export.arg("--dry-run");
            }
            error(
                export.env("PROBE_BACKEND_LOG", &log).output().unwrap(),
                "is tracked",
            );
            assert!(!log.exists());
            assert!(!f.root.join(target).exists());
        }
        fs::write(f.root.join(target), b"pending plaintext").unwrap();
        error(f.seal(&[]), "is tracked");
        assert_eq!(fs::read(f.root.join(target)).unwrap(), b"pending plaintext");
    }
}

#[test]
fn file_groups_check_nested_git_targets_even_outside_a_parent_repository() {
    let f = Fixture::sealed();
    // The signing target's parent is absent: discover from its closest existing ancestor.
    fs::create_dir(f.root.join("other")).unwrap();
    fixture_git(&f.root.join("other"), &["init"]);
    let log = f.root.join("backend-log");
    error(
        f.run("check")
            .env("PROBE_BACKEND_LOG", &log)
            .output()
            .unwrap(),
        "must be ignored",
    );
    assert!(!log.exists());
    assert!(!f.root.join(".signing/key").exists());
    fs::write(f.root.join("other/.gitignore"), "password\n").unwrap();
    good(f.run("check").output().unwrap());
    // An outer ignore rule must not hide the nested repository's own policy.
    fixture_git(&f.root, &["init"]);
    fs::write(f.root.join(".gitignore"), ".signing/\nother/\n").unwrap();
    fs::remove_file(f.root.join("other/.gitignore")).unwrap();
    error(f.run("check").output().unwrap(), "must be ignored");
    fs::write(f.root.join("other/.gitignore"), "password\n").unwrap();
    good(f.run("check").output().unwrap());
    fs::write(f.root.join("other/password"), "tracked fixture").unwrap();
    fixture_git(&f.root.join("other"), &["add", "--force", "password"]);
    fs::remove_file(f.root.join("other/password")).unwrap();
    error(f.run("check").output().unwrap(), "is tracked");
    assert!(!f.root.join("other/password").exists());
    // Sealing must also reject a non-ignored target in the nested repository.
    fs::write(f.root.join("other/password"), []).unwrap();
    error(f.seal(&[]), "is tracked");
}

#[test]
fn file_groups_stop_on_git_discovery_errors_before_decrypting() {
    let f = Fixture::sealed();
    fixture_git(&f.root, &["init"]);
    fs::write(f.root.join(".git/config"), "[broken\n").unwrap();
    let log = f.root.join("backend-log");
    error(
        f.run("check")
            .env("PROBE_BACKEND_LOG", &log)
            .output()
            .unwrap(),
        "cannot inspect Git repository",
    );
    assert!(!log.exists());
    assert!(!f.root.join(".signing/key").exists());
    assert!(!f.root.join("other/password").exists());
    fs::create_dir(f.root.join(".signing")).unwrap();
    fs::create_dir(f.root.join("other")).unwrap();
    fs::write(f.root.join(".signing/key"), [0, 255, 10, 13, 128]).unwrap();
    fs::write(f.root.join("other/password"), []).unwrap();
    error(f.seal(&[]), "cannot inspect Git repository");
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        [0, 255, 10, 13, 128]
    );
}

#[test]
fn file_groups_accept_only_confirmed_git_absence_at_mount_boundaries() {
    const BOUNDARY: &str = "fatal: not a git repository (or any parent up to mount point /tmp)\nStopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).\n";
    for (stderr, stdout, code, marker, accepted) in [
        (BOUNDARY.to_owned(), "", "128", false, true),
        (BOUNDARY.replace('\n', "\r\n"), "", "128", false, true),
        (BOUNDARY.to_owned(), "", "128", true, false),
        (BOUNDARY.to_owned(), "", "1", false, false),
        (BOUNDARY.to_owned(), "unexpected\n", "128", false, false),
        (
            format!("{BOUNDARY}fatal: bad config\n"),
            "",
            "128",
            false,
            false,
        ),
        (
            "fatal: not a git repository (or any parent up to mount point /tmp)\n".into(),
            "",
            "128",
            false,
            false,
        ),
        (
            "fatal: detected dubious ownership in repository\n".into(),
            "",
            "128",
            false,
            false,
        ),
        ("fatal: bad config\n".into(), "", "128", false, false),
    ] {
        let f = Fixture::sealed();
        if marker {
            fs::write(f.root.join(".git"), "gitdir: missing\n").unwrap();
        }
        let bin = f.root.join("git-bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(PROBE_BINARY.0.join(exe("probe")), bin.join(exe("git"))).unwrap();
        let path = std::env::join_paths([bin, PROBE_BINARY.0.clone()].into_iter().chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let log = f.root.join("backend-log");
        for mut command in [f.run("check"), f.export()] {
            let output = command
                .env("PATH", &path)
                .env("PROBE_GIT_STDERR", &stderr)
                .env("PROBE_GIT_STDOUT", stdout)
                .env("PROBE_GIT_EXIT", code)
                .env("PROBE_BACKEND_LOG", &log)
                .output()
                .unwrap();
            if accepted {
                good(output);
            } else {
                error(output, "cannot inspect Git repository");
                assert!(!log.exists());
                assert!(!f.root.join(".signing/key").exists());
                assert!(!f.root.join("other/password").exists());
            }
        }
    }
}

#[test]
fn file_groups_preserve_exact_child_stdout_and_keep_preview_on_stderr() {
    let f = Fixture::sealed();
    let output = f.run("output").output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, [0, 255, 10, 13, 128]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Would decrypt temporarily"));
    assert!(!f.root.join(".signing/key").exists());
    let preview = f
        .command()
        .args([
            "env",
            "run",
            "--file-group",
            "signing",
            "--dry-run",
            "--",
            "nonexistent-command",
        ])
        .output()
        .unwrap();
    assert!(preview.status.success());
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Would decrypt temporarily"));
    assert!(!String::from_utf8_lossy(&preview.stderr).contains("Would decrypt temporarily"));
}

#[cfg(unix)]
#[test]
fn file_groups_reject_links_and_create_private_files() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    fs::hard_link(f.root.join(".signing/key"), f.root.join("alias")).unwrap();
    error(f.seal(&[]), "hard link");
    fs::remove_file(f.root.join("alias")).unwrap();
    fs::rename(f.root.join(".signing"), f.root.join("real-signing")).unwrap();
    symlink("real-signing", f.root.join(".signing")).unwrap();
    error(f.seal(&[]), "linked file-group path");
    fs::remove_file(f.root.join(".signing")).unwrap();
    fs::rename(f.root.join("real-signing"), f.root.join(".signing")).unwrap();
    f.prepare();
    let mut child = f
        .run("wait")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(&f.root.join("ready"));
    f.assert_mode(".signing/key", 0o600);
    f.assert_mode(".signing", 0o700);
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    assert!(!child.wait().unwrap().success());
    assert!(!f.root.join(".signing").exists());
}

#[cfg(unix)]
#[test]
fn file_groups_serialize_conflicting_runs_and_clean_on_interrupt() {
    let f = Fixture::sealed();
    let child = f
        .run("wait")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(&f.root.join("ready"));
    error(f.run("check").output().unwrap(), "already exists");
    // Seal shares locks with run even though it reads existing targets.
    error(f.seal(&[]), "another Shine file-group operation");
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(130));
    f.assert_plaintext_dirs_absent();
    good(f.run("check").output().unwrap());
}

#[cfg(unix)]
fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        assert!(Instant::now() < deadline, "probe did not become ready");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn file_groups_recheck_snapshots_and_reject_oversized_or_non_ciphertext_inputs() {
    let f = Fixture::new();
    let log = f.root.join("backend-log");
    let out = f
        .command()
        .env("PROBE_MUTATE", "shine.workspace.toml")
        .args(["env", "secret", "seal", "--file-group", "signing"])
        .output()
        .unwrap();
    error(out, "workspace changed");
    assert!(!f.root.join(".secrets").exists());
    good(f.seal(&[]));
    fs::write(f.root.join(".secrets/test/key.enc"), "unrelated file").unwrap();
    let out = f
        .command()
        .env("PROBE_BACKEND_LOG", &log)
        .args(["env", "secret", "seal", "--file-group", "signing"])
        .output()
        .unwrap();
    error(out, "ciphertext");
    assert!(!log.exists());
    fs::remove_dir_all(f.root.join(".secrets")).unwrap();
    let file = fs::OpenOptions::new()
        .write(true)
        .open(f.root.join(".signing/key"))
        .unwrap();
    file.set_len(16 * 1024 * 1024 + 1).unwrap();
    error(f.seal(&[]), "size limit");
    assert!(!f.root.join(".secrets").exists());
}

#[test]
fn file_groups_cli_rejects_conflicting_or_unscoped_flags() {
    let f = Fixture::new();
    for args in [
        vec![
            "env",
            "secret",
            "seal",
            "source.toml",
            "--file-group",
            "signing",
        ],
        vec!["env", "secret", "seal", "--remove-plaintext"],
        vec!["env", "secret", "seal", "--dry-run"],
        vec![
            "env",
            "run",
            "--file-group",
            "signing",
            "--no-workspace",
            "--",
            "true",
        ],
        vec![
            "env",
            "run",
            "--file-group",
            "signing",
            "--secret-broker",
            "--",
            "true",
        ],
        vec!["env", "run", "--dry-run", "--", "true"],
    ] {
        assert!(!f.command().args(args).output().unwrap().status.success());
    }
    good(f.seal(&["--remove-plaintext", "--dry-run"]));
    assert!(f.root.join(".signing/key").exists());
}

#[test]
fn file_group_options_never_reach_ordinary_run_or_seal() {
    let f = Fixture::new();
    let log = f.root.join("invoked");
    let file = f.root.join("plain.toml");
    let contents = b"version=1\n[plain]\nUX='plain'\n";
    fs::write(&file, contents).unwrap();
    let permissions = file.metadata().unwrap().permissions();
    let check = |args: &[&str]| {
        let out = f
            .command()
            .env("PROBE_BACKEND_LOG", &log)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(!log.exists());
    };
    for flags in [
        "--no-workspace --dry-run",
        "--dry-run --no-workspace --with UX",
        "--with UX --dry-run",
        "--secret-broker --dry-run",
        "--dry-run --secret-broker --no-workspace",
    ] {
        let mut args = vec!["env", "run"];
        args.extend(flags.split_whitespace());
        args.extend(["--", "age", "--version"]);
        check(&args);
    }
    for flags in ["--dry-run", "--mode test", "--remove-plaintext"] {
        for tail in [format!("plain.toml {flags}"), format!("{flags} plain.toml")] {
            let mut args = vec!["env", "secret", "seal"];
            args.extend(tail.split_whitespace());
            check(&args);
        }
    }
    assert_eq!(fs::read(&file).unwrap(), contents);
    assert_eq!(file.metadata().unwrap().permissions(), permissions);
    assert!(!f.root.join(".shine-seal.lock").exists());
    good(
        f.command()
            .env("PROBE_BACKEND_LOG", &log)
            .args([
                "env",
                "run",
                "--no-workspace",
                "--",
                "age",
                "--version",
                "--dry-run",
            ])
            .output()
            .unwrap(),
    );
    assert!(log.exists());
}

#[cfg(unix)]
#[test]
fn file_groups_roll_back_partial_materialization_and_keep_failed_child_status() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::sealed();
    fs::create_dir(f.root.join("other")).unwrap();
    fs::set_permissions(f.root.join("other"), fs::Permissions::from_mode(0o500)).unwrap();
    let output = f.run("check").output().unwrap();
    fs::set_permissions(f.root.join("other"), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!output.status.success());
    assert!(!f.root.join(".signing").exists());
    assert!(!f.root.join("other/password").exists());
    let root = f.root.with_extension("display\nFORGED=path\r\t\u{1b}中文");
    fs::rename(&f.root, &root).unwrap();
    f.root = root;
    let output = f.run_with_exit_code("replace", 42);
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("cleanup failed"));
    assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
    assert!(
        !stderr.lines().any(|line| line.starts_with("FORGED=")),
        "{stderr:?}"
    );
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        b"replacement"
    );
}

#[test]
fn file_groups_recheck_targets_before_plaintext_deletion() {
    let f = Fixture::new();
    let output = f
        .command()
        .env("PROBE_MUTATE", ".signing/key")
        .args([
            "env",
            "secret",
            "seal",
            "--file-group",
            "signing",
            "--file-group",
            "account",
            "--remove-plaintext",
        ])
        .output()
        .unwrap();
    error(output, "file changed");
    assert!(f.root.join(".signing/key").exists());
    assert!(f.root.join("other/password").exists());
    assert!(!f.root.join(".secrets").exists());
}

#[test]
fn file_export_persists_binary_and_empty_files_without_changing_inputs() {
    for mode in ["test", "prod"] {
        let f = Fixture::new();
        good(f.seal(&["--mode", mode, "--remove-plaintext"]));
        let workspace = fs::read(f.root.join("shine.workspace.toml")).unwrap();
        let source = f.root.join(format!(".secrets/{mode}/key.enc"));
        let cipher = fs::read(&source).unwrap();
        let output = f
            .export_groups(mode, &["signing", "account", "signing"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("Exported 2 files"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("remain on disk"));
        good(output);
        f.assert_exported_files();
        assert_eq!(fs::read(source).unwrap(), cipher);
        assert_eq!(
            fs::read(f.root.join("shine.workspace.toml")).unwrap(),
            workspace
        );
        error(
            f.command()
                .args([
                    "env",
                    "run",
                    "--mode",
                    mode,
                    "--file-group",
                    "signing",
                    "--",
                    "never-started",
                ])
                .output()
                .unwrap(),
            "plaintext target already exists",
        );
        error(
            f.export_groups(mode, &["signing"]).output().unwrap(),
            "plaintext target already exists",
        );
    }
}

#[test]
fn file_export_preview_and_preflight_never_decrypt_or_compile_env_sources() {
    let f = Fixture::sealed();
    let workspace = f.root.join("shine.workspace.toml");
    let text = fs::read_to_string(&workspace)
        .unwrap()
        .replace("[env]", "[env]\nfiles=['missing-env-source.toml']");
    fs::write(&workspace, text).unwrap();
    let log = f.root.join("backend-log");
    let output = f
        .export()
        .arg("--dry-run")
        .env("PROBE_BACKEND_LOG", &log)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("Would export plaintext"));
    good(output);
    assert!(!log.exists());
    assert!(!f.root.join(".signing").exists());
    good(f.export().output().unwrap());
    assert!(f.root.join(".signing/key").exists());
}

#[test]
fn file_export_invalid_selection_and_existing_targets_fail_before_backend() {
    let f = Fixture::sealed();
    let log = f.root.join("backend-log");
    error(
        f.export()
            .args(["--file-group", "unknown"])
            .env("PROBE_BACKEND_LOG", &log)
            .output()
            .unwrap(),
        "unknown file group",
    );
    let output = f
        .export_groups("missing", &["signing"])
        .env("PROBE_BACKEND_LOG", &log)
        .output()
        .unwrap();
    error(output, "undeclared file-group mode");
    fs::create_dir(f.root.join("other")).unwrap();
    fs::write(f.root.join("other/password"), "existing").unwrap();
    error(
        f.export().env("PROBE_BACKEND_LOG", &log).output().unwrap(),
        "plaintext target already exists",
    );
    assert!(!log.exists());
    assert!(!f.root.join(".signing").exists());
    assert_eq!(
        fs::read(f.root.join("other/password")).unwrap(),
        b"existing"
    );
}

#[test]
fn file_export_decrypt_failure_and_snapshot_changes_leave_no_plaintext() {
    for mutation in ["decrypt", "second-decrypt", "workspace", "ciphertext"] {
        let f = Fixture::sealed();
        let mut cmd = f.export();
        let expected = match mutation {
            "decrypt" => {
                cmd.env("PROBE_FAIL_DECRYPT", "1");
                "file decryption failed"
            }
            "second-decrypt" => {
                cmd.env("PROBE_FAIL_SECOND", f.root.join("counter"));
                "file decryption failed"
            }
            "workspace" => {
                cmd.env("PROBE_MUTATE", "shine.workspace.toml");
                "workspace changed"
            }
            _ => {
                cmd.env("PROBE_MUTATE", ".secrets/test/key.enc");
                "file changed during operation"
            }
        };
        let output = cmd.output().unwrap();
        assert!(!String::from_utf8_lossy(&output.stderr).contains("must-not-leak-plaintext"));
        error(output, expected);
        f.assert_plaintext_dirs_absent();
    }
}

#[test]
fn file_export_rechecks_late_targets_and_shares_locks_across_config_scopes() {
    let f = Fixture::sealed();
    let mut first = f.blocked_export();
    f.await_export(&mut first);
    let second_state = f.root.join("second-state");
    fs::create_dir(&second_state).unwrap();
    fs::write(second_state.join("config.toml"), "schema_version=3\n").unwrap();
    error(
        f.export()
            .env("SHINE_CONFIG_DIR", &second_state)
            .output()
            .unwrap(),
        "another Shine file-group operation is active",
    );
    error(
        f.run("check").output().unwrap(),
        "another Shine file-group operation is active",
    );
    fs::create_dir(f.root.join("other")).unwrap();
    fs::write(f.root.join("other/password"), "late winner").unwrap();
    f.release_export();
    error(
        first.wait_with_output().unwrap(),
        "plaintext target already exists",
    );
    assert!(!f.root.join(".signing").exists());
    assert_eq!(
        fs::read(f.root.join("other/password")).unwrap(),
        b"late winner"
    );
}

#[test]
fn file_export_git_policy_follows_nested_targets_and_fails_closed() {
    for policy in ["ignored", "unignored", "tracked", "broken"] {
        let f = Fixture::sealed();
        fixture_git(&f.root, &["init"]);
        fs::write(f.root.join(".gitignore"), ".signing/\nother/\n").unwrap();
        fs::create_dir(f.root.join("other")).unwrap();
        fixture_git(&f.root.join("other"), &["init"]);
        if policy == "ignored" {
            fs::write(f.root.join("other/.gitignore"), "password\n").unwrap();
        }
        if policy == "tracked" {
            fs::write(f.root.join("other/password"), "tracked").unwrap();
            fixture_git(&f.root.join("other"), &["add", "password"]);
            fs::remove_file(f.root.join("other/password")).unwrap();
            fs::write(f.root.join("other/.gitignore"), "password\n").unwrap();
        }
        if policy == "broken" {
            fs::write(f.root.join("other/.git/config"), "[broken\n").unwrap();
        }
        let log = f.root.join("backend-log");
        let output = f.export().env("PROBE_BACKEND_LOG", &log).output().unwrap();
        if policy == "ignored" {
            good(output);
        } else {
            error(
                output,
                match policy {
                    "tracked" => "is tracked",
                    "broken" => "cannot inspect Git repository",
                    _ => "must be ignored",
                },
            );
            assert!(!log.exists());
            assert!(!f.root.join(".signing").exists());
            assert!(!f.root.join("other/password").exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn file_export_uses_private_permissions_and_rejects_links() {
    use std::os::unix::fs::symlink;
    let f = Fixture::sealed();
    symlink("missing", f.root.join("other")).unwrap();
    error(f.export().output().unwrap(), "linked file-group path");
    fs::remove_file(f.root.join("other")).unwrap();
    good(f.export().output().unwrap());
    for target in [".signing/key", "other/password"] {
        f.assert_mode(target, 0o600);
    }
    for directory in [".signing", "other"] {
        f.assert_mode(directory, 0o700);
    }
}

#[cfg(unix)]
#[test]
fn file_export_interrupt_during_authorization_releases_locks() {
    let f = Fixture::sealed();
    let mut child = f.blocked_export();
    f.await_export(&mut child);
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    error(
        child.wait_with_output().unwrap(),
        "file-group preparation interrupted",
    );
    f.assert_plaintext_dirs_absent();
    good(f.export().output().unwrap());
}

#[test]
fn file_export_age_preserves_binary_files_and_phone_authorization() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let f = Fixture::sealed();
    f.configure_phone_identity();
    for (name, payload) in [("key", &b"fixture"[..]), ("password", &b"empty"[..])] {
        let bytes = [b"age-encryption.org/v1\n".as_slice(), payload].concat();
        let cipher = format!("age:{}", B64.encode(bytes));
        fs::write(f.root.join(format!(".secrets/test/{name}.enc")), &cipher).unwrap();
    }
    let output = f
        .export()
        .env("AGE_PLUGIN_PHONE_TRANSPORT", "qr")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("phone-authorization-prompt"));
    assert!(!output.stdout.contains(&255));
    good(output);
    f.assert_exported_files();
}

// Frozen hybrid wire fixture: both stand-in wrappers transport the data key;
// the real in-process AEAD still authenticates the envelope and binary plaintext.
fn hybrid_file_fixture(plaintext: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use chacha20poly1305::{
        KeyInit, XChaCha20Poly1305,
        aead::{Aead, Payload},
    };
    let nonce = [9u8; 24];
    let key = [7u8; 32];
    let material: Vec<u8> = nonce.into_iter().chain(key).collect();
    let wrapped = format!("shine-hybrid-key-v1:{}", B64.encode(material));
    let mut gpg = vec![0xc1, 10, 3, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xd2, 0xff];
    gpg.extend_from_slice(&((wrapped.len() + 1) as u32).to_be_bytes());
    gpg.push(1);
    gpg.extend_from_slice(wrapped.as_bytes());
    let age = format!("age-encryption.org/v1\n{wrapped}");
    let mut bytes = vec![1, 1];
    bytes.extend_from_slice(&nonce);
    for length in [gpg.len(), age.len(), plaintext.len() + 16] {
        bytes.extend_from_slice(&(length as u32).to_be_bytes());
    }
    bytes.extend_from_slice(&gpg);
    bytes.extend_from_slice(age.as_bytes());
    let cipher = XChaCha20Poly1305::new_from_slice(&key).unwrap();
    let data = cipher
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: plaintext,
                aad: &bytes,
            },
        )
        .unwrap();
    bytes.extend_from_slice(&data);
    format!("hybrid:{}", B64.encode(bytes))
}

#[test]
fn f08_list_and_secret_export_ignore_both_cwd_decoys_and_never_downgrade() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let f = Fixture::new();
    let identity = f.runtime_identity();
    let cipher = B64.encode(b"age-encryption.org/v1\nprotected");
    let config = f.root.join("state/config.toml");
    let env = format!("[env]\nTOKEN='plain-decoy'\nTOKEN_SECRET='age:{cipher}'\n");
    let log = f.root.join("age-calls");
    for project in ["A", "B"] {
        let cwd = f.root.join(project);
        fs::create_dir_all(cwd.join("age")).unwrap();
        fs::write(cwd.join("shine.config.toml"), "[env]\n").unwrap();
        fs::write(
            cwd.join("age/identity.txt"),
            "# recipient: age1decoy\nAGE-PLUGIN-PHONE-1DECOY\n",
        )
        .unwrap();
        let run = |args: &[&str]| {
            f.command()
                .current_dir(&cwd)
                .env("PROBE_IDENTITY", &identity)
                .env("PROBE_AGE_TRANSPORT", &log)
                .args(["env", "secret"])
                .args(args)
                .output()
                .unwrap()
        };
        fs::write(&config, format!("schema_version=3\n{env}")).unwrap();
        let listed = run(&["identity", "list"]);
        assert!(
            listed.status.success()
                && String::from_utf8_lossy(&listed.stdout).ends_with("  age1runtime\n"),
            "{listed:?}"
        );
        let export = run(&["export", "TOKEN"]);
        assert!(
            export.status.success()
                && String::from_utf8_lossy(&export.stdout).contains("protected"),
            "{export:?}"
        );
        assert_eq!(fs::read_to_string(&log).unwrap(), "decrypt\n");
        fs::remove_file(&log).unwrap();
        let missing = toml::Value::try_from(f.root.join("state/missing")).unwrap();
        fs::write(
            &config,
            format!("schema_version=3\nage_identity={missing}\n{env}"),
        )
        .unwrap();
        let rejected = run(&["export", "TOKEN"]);
        assert!(rejected.stdout.is_empty() && !log.exists());
        error(rejected, "identity file not found");
    }
}

// The caller has its own project below the selected definition. A lexical
// ancestor walk over "../custom.toml" would incorrectly rediscover the caller.
fn policy_fixture(owner: &str, workspace: &str) -> Fixture {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let f = Fixture::new();
    f.runtime_identity();
    fs::create_dir(f.root.join("caller")).unwrap();
    fs::write(f.root.join("caller/shine.config.toml"),
        "secret_backend='age'\nage_recipients=['age1caller']\ngpg_recipients=['AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA']\n[env]\nTOKEN='caller-value'\n").unwrap();
    fs::write(
        f.root.join("state/config.toml"),
        "schema_version=3\ngpg_recipients=['user']\nhybrid_decrypt_backend='age'\n",
    )
    .unwrap();
    if !owner.is_empty() {
        fs::write(f.root.join("shine.config.toml"), owner).unwrap();
    }
    fs::remove_file(f.root.join("shine.workspace.toml")).unwrap();
    fs::write(f.root.join("custom.toml"), format!(
        "version=3\n[env]\ndefault_mode='test'\nmodes=['test']\nfiles=['values.toml']\n[env.encryption]\n{workspace}\n[[file_groups.signing.files]]\nsource='.secrets/{{mode}}/key.enc'\ntarget='.signing/key'\n"
    )).unwrap();
    let data = B64.encode(b"age-encryption.org/v1\nversion=1\n[values]\nTEST_ALIAS='workspace'\n");
    fs::write(
        f.root.join("values.toml"),
        format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='age:{data}'\n"),
    )
    .unwrap();
    f
}

impl Fixture {
    fn policy_command(&self, args: &[&str]) -> Command {
        let home = self.root.join("home");
        fs::write(self.root.join("gpg-calls"), "").unwrap();
        for dir in ["AppData/Local", "AppData/Roaming"] {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        let mut cmd = self.command();
        cmd.current_dir(self.root.join("caller"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env_remove("SUDO_USER")
            .env_remove("TEST_ALIAS")
            .env("PROBE_RECIPIENTS", self.root.join("recipients"))
            .env("PROBE_BACKEND_LOG", self.root.join("called"))
            .env("PROBE_AGE_TRANSPORT", self.root.join("age-calls"))
            .env("PROBE_DECRYPT_LOG", self.root.join("gpg-calls"))
            .args(["env"])
            .args(args);
        cmd
    }
}

const CACHE_GPG: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
fn cache_fixture(hybrid: bool) -> Fixture {
    let policy = if hybrid {
        format!(
            "backend='hybrid'\ngpg_recipients=['{CACHE_GPG}']\nage_recipients=['age1workspace']"
        )
    } else {
        String::new()
    };
    let f = policy_fixture("gpg_recipients=['owner']", &policy);
    if hybrid {
        fs::write(
            f.root.join("shine.config.local.toml"),
            "hybrid_decrypt_backend='gpg'",
        )
        .unwrap();
    }
    f
}

impl Fixture {
    fn cache_command(&self) -> Command {
        self.policy_command(&[
            "run",
            "--workspace",
            "../custom.toml",
            "--",
            "probe",
            "read-alias",
        ])
    }
    fn cache_file(&self, suffix: &str) -> PathBuf {
        let base = if cfg!(windows) {
            r"home\AppData\Local"
        } else if cfg!(target_os = "macos") {
            "home/Library/Caches"
        } else {
            "home/cache"
        };
        let id = shine_core::digest::sha256_hex(
            self.root
                .canonicalize()
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        );
        self.root
            .join(base)
            .join("shine")
            .join("projects")
            .join(id)
            .join(format!("env-test{suffix}.toml"))
    }
    fn cache_run(&self) {
        let out = self.cache_command().output().unwrap();
        assert!(
            out.status.success() && out.stdout == b"workspace\n" && out.stderr.is_empty(),
            "{out:?}"
        );
    }
}

#[test]
fn f09_cache_tracks_only_effective_ordered_recipients_and_backend() {
    let f = cache_fixture(false);
    let owner = f.root.join("shine.config.toml");
    let recipients = f.root.join("recipients");
    f.cache_run();
    fs::write(
        f.root.join("caller/shine.config.toml"),
        "gpg_recipients=['other']",
    )
    .unwrap();
    f.cache_run();
    assert_eq!(fs::read_to_string(&recipients).unwrap(), "gpg owner\n");
    assert_eq!(
        fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
        "decrypt\n"
    );
    for policy in [
        "gpg_recipients=['one','two']",
        "gpg_recipients=['two','one']",
        "secret_backend='age'\nage_recipients=['age1owner']",
    ] {
        fs::write(&owner, policy).unwrap();
        f.cache_run();
        f.cache_run();
    }
    assert_eq!(
        fs::read_to_string(&recipients).unwrap(),
        "gpg owner\ngpg one,two\ngpg two,one\nage age1owner\n"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("age-calls")).unwrap(),
        "decrypt\ndecrypt\ndecrypt\ndecrypt\nencrypt\nreadback\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(f.cache_file("")).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn f09_cache_failed_decrypt_does_not_retry_sources_or_launch() {
    for hybrid in [false, true] {
        let f = cache_fixture(hybrid);
        f.cache_run();
        let cache = f.cache_file(if hybrid { "-hybrid-local-gpg" } else { "" });
        let before = fs::read(&cache).unwrap();
        let child = f.root.join("caller/child-started");
        fs::remove_file(&child).unwrap();
        let out = f
            .cache_command()
            .env("PROBE_FAIL_DECRYPT", "1")
            .output()
            .unwrap();
        assert_eq!(
            fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
            "decrypt\n"
        );
        assert!(
            !out.status.success() && !child.exists() && out.stdout.is_empty(),
            "{out:?}"
        );
        assert_eq!(
            fs::read_to_string(f.root.join("age-calls")).unwrap(),
            "decrypt\n"
        );
        let diagnostic = String::from_utf8(out.stderr).unwrap();
        assert!(
            diagnostic.contains("decrypting environment cache")
                && diagnostic.contains(&cache.canonicalize().unwrap().display().to_string())
                && diagnostic.contains("move only this cache file aside")
                && diagnostic.contains("gpg decrypt failed"),
            "{diagnostic:?}"
        );
        assert_eq!(fs::read(&cache).unwrap(), before);
        let saved = cache.with_extension("saved");
        fs::rename(&cache, &saved).unwrap();
        f.cache_run();
        assert_eq!(fs::read(saved).unwrap(), before);
        assert!(cache.is_file());
        assert_eq!(
            fs::read_to_string(f.root.join("age-calls")).unwrap(),
            "decrypt\ndecrypt\n"
        );
    }
}

#[test]
fn f09_cache_recovery_names_the_file_read_before_directory_retarget() {
    for hybrid in [false, true] {
        let f = cache_fixture(hybrid);
        f.cache_run();
        let cache = f.cache_file(if hybrid { "-hybrid-local-gpg" } else { "" });
        let alias = cache.parent().unwrap();
        let original = f
            .root
            .join(if cfg!(unix) { "first\ncache" } else { "first" });
        let replacement = f.root.join("second");
        fs::rename(alias, &original).unwrap();
        fs::create_dir(&replacement).unwrap();
        let link = |target: &std::path::Path| {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, alias).unwrap();
            #[cfg(windows)]
            {
                let out = Command::new("cmd.exe")
                    .args(["/d", "/c", "mklink", "/J"])
                    .arg(alias)
                    .arg(target)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        };
        link(&original);
        let first = cache.canonicalize().unwrap();
        let before = fs::read(&first).unwrap();
        fs::copy(&first, replacement.join(cache.file_name().unwrap())).unwrap();
        let child = f.root.join("caller/child-started");
        fs::remove_file(&child).unwrap();
        let mut cmd = f.cache_command();
        cmd.env("PROBE_FAIL_DECRYPT", "1");
        let out = f.during_seal(cmd, false, || {
            fs::rename(alias, f.root.join("old-link")).unwrap();
            link(&replacement);
        });
        let second = cache.canonicalize().unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), before);
        assert_eq!(fs::read(&second).unwrap(), before);
        assert!(
            !out.status.success() && out.stdout.is_empty() && !child.exists(),
            "{out:?}"
        );
        let diagnostic = String::from_utf8(out.stderr).unwrap();
        let expected = first.display().to_string().replace('\n', "\\n");
        assert!(
            diagnostic.contains(&format!(
                "decrypting environment cache {expected} failed: gpg decrypt failed"
            )) && !diagnostic.contains(&cache.display().to_string())
                && !diagnostic.contains(&second.display().to_string()),
            "{diagnostic:?}"
        );
    }
}

#[test]
fn f09_cache_phone_failure_escapes_captured_error_and_path() {
    let f = policy_fixture("", "backend='age'\nage_recipients=['age1workspace']");
    let cache = f.cache_file("");
    #[cfg(unix)]
    let home = f.root.join("cache\nhome");
    #[cfg(unix)]
    let cache = home.join(cache.strip_prefix(f.root.join("home")).unwrap());
    let run = |fail| {
        let mut cmd = f.cache_command();
        #[cfg(unix)]
        cmd.env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"));
        cmd.env("AGE_PLUGIN_PHONE_TRANSPORT", "wifi")
            .env_remove("AGE_PLUGIN_PHONE_MESSAGES")
            .env("NO_COLOR", "1");
        if fail {
            cmd.env("PROBE_FAIL_DECRYPT", "1");
        }
        cmd.output().unwrap()
    };
    good(run(false));
    let before = fs::read(&cache).unwrap();
    let child = f.root.join("caller/child-started");
    fs::remove_file(&child).unwrap();
    let out = run(true);
    assert!(
        !out.status.success() && out.stdout.is_empty() && !child.exists(),
        "{out:?}"
    );
    assert_eq!(fs::read(&cache).unwrap(), before);
    assert_eq!(
        fs::read_to_string(f.root.join("age-calls")).unwrap(),
        "decrypt\nencrypt\nreadback\n"
    );
    let diagnostic = String::from_utf8(out.stderr).unwrap();
    let path = cache
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\n', "\\n");
    assert!(
        diagnostic
            .lines()
            .any(|line| line.contains("decrypting environment cache")
                && line.contains(&path)
                && line.contains(r"phone denied\r\nfake-row\t\u{1b}[31m"))
            && !diagnostic.contains(['\r', '\t', '\x1b'])
            && !diagnostic.contains("\nfake-row"),
        "{diagnostic:?}"
    );
}

#[test]
fn f09_cache_publication_rechecks_sources_policy_preference_and_target() {
    let mut stale = Vec::new();
    for hybrid in [false, true] {
        for change in [
            "source-before",
            "new-source",
            "user",
            "policy",
            "source",
            "workspace",
            "target",
            "new-target",
            "preference",
        ] {
            if !hybrid && change == "preference" {
                continue;
            }
            let f = cache_fixture(hybrid);
            if change == "new-source" {
                let ws = f.root.join("custom.toml");
                fs::write(
                    &ws,
                    fs::read_to_string(&ws)
                        .unwrap()
                        .replace("['values.toml']", "['values.toml','optional.toml']"),
                )
                .unwrap();
            }
            let cache = f.cache_file(if hybrid { "-hybrid-local-gpg" } else { "" });
            f.cache_run();
            let before = fs::read(&cache).unwrap();
            let source = f.root.join("values.toml");
            fs::write(&source, fs::read_to_string(&source).unwrap() + "\n# miss\n").unwrap();
            fs::remove_file(f.root.join("recipients")).unwrap();
            if change == "new-target" {
                fs::remove_file(&cache).unwrap();
            }
            let edited = match change {
                "new-source" => f.root.join("optional.toml"),
                "user" => f.root.join("state/config.toml"),
                "policy" => f.root.join("shine.config.toml"),
                "workspace" => f.root.join("custom.toml"),
                "preference" => f.root.join("shine.config.local.toml"),
                "target" | "new-target" => cache.clone(),
                _ => source,
            };
            let mut cmd = f.cache_command();
            let early = change == "source-before";
            if early {
                cmd.env("PROBE_PAUSE_SOURCE", "1");
            }
            let replacement = b"# PRIVATE_EDIT_CANARY\n";
            let out = f.during_seal(cmd, !early, || fs::write(&edited, replacement).unwrap());
            assert!(
                out.status.success() && out.stdout == b"workspace\n",
                "{out:?}"
            );
            let stderr = String::from_utf8(out.stderr).unwrap();
            assert!(!stderr.contains("PRIVATE_EDIT_CANARY"));
            if fs::read(&cache).unwrap()
                != if edited == cache {
                    replacement.as_slice()
                } else {
                    &before
                }
                || !stderr.contains("could not update environment cache")
                || f.root.join("recipients").exists() == early
            {
                stale.push((hybrid, change, stderr));
            }
        }
    }
    assert!(stale.is_empty(), "{stale:?}");
}

#[test]
fn f09_cache_hybrid_empty_gpg_output_preserves_old_cache() {
    let f = cache_fixture(true);
    f.cache_run();
    let cache = f.cache_file("-hybrid-local-gpg");
    let before = fs::read(&cache).unwrap();
    f.cache_run();
    assert_eq!(
        fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
        "decrypt\n"
    );
    let ws = f.root.join("custom.toml");
    fs::write(&ws, fs::read_to_string(&ws).unwrap() + "\n# miss\n").unwrap();
    let out = f
        .cache_command()
        .env("PROBE_EMPTY_ENCRYPT", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stdout == b"workspace\n",
        "{out:?}"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("recipients")).unwrap(),
        format!("gpg {CACHE_GPG}!\n").repeat(2)
    );
    assert!(
        fs::read(cache).unwrap() == before
            && String::from_utf8_lossy(&out.stderr).contains("could not update environment cache"),
        "{out:?}"
    );
}

#[test]
fn f09_cache_rejects_relabelled_ciphertext_and_skips_removed_policy() {
    let f = cache_fixture(false);
    let cache = f.cache_file("");
    let owner = f.root.join("shine.config.toml");
    let read = || toml::from_str::<toml::Value>(&fs::read_to_string(&cache).unwrap()).unwrap();
    f.cache_run();
    let old = read();
    fs::write(&owner, "gpg_recipients=['new']").unwrap();
    f.cache_run();
    let mut current = read();
    current["modes"]["test"]["data"] = old["modes"]["test"]["data"].clone();
    let before = toml::to_string(&current).unwrap();
    fs::write(&cache, &before).unwrap();
    let out = f.cache_command().output().unwrap();
    assert!(out.stdout.is_empty());
    error(out, "integrity validation");
    assert_eq!(
        fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
        "decrypt\n"
    );
    fs::write(&owner, "").unwrap();
    fs::write(f.root.join("state/config.toml"), "schema_version=3\n").unwrap();
    f.cache_run();
    assert_eq!(fs::read_to_string(f.root.join("gpg-calls")).unwrap(), "");
    assert_eq!(
        fs::read_to_string(f.root.join("age-calls")).unwrap(),
        "decrypt\ndecrypt\ndecrypt\n"
    );
    assert_eq!(fs::read_to_string(cache).unwrap(), before);
}

#[test]
fn f09_cache_hybrid_age_requires_workspace_recipients() {
    for present in [false, true] {
        let f = policy_fixture(
            "age_recipients=['age1owner']",
            if present {
                "age_recipients=['age1workspace']"
            } else {
                ""
            },
        );
        let encrypted = hybrid_file_fixture(b"version=1\n[values]\nTEST_ALIAS='workspace'\n");
        fs::write(
            f.root.join("values.toml"),
            format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{encrypted}'\n"),
        )
        .unwrap();
        f.cache_run();
        f.cache_run();
        let recipients = f.root.join("recipients");
        assert_eq!(f.cache_file("-hybrid-local-age").exists(), present);
        assert!(!f.cache_file("").exists());
        if present {
            assert_eq!(
                fs::read_to_string(recipients).unwrap(),
                "age age1workspace\n"
            );
        } else {
            assert!(!recipients.exists());
        }
        assert_eq!(
            fs::read_to_string(f.root.join("age-calls")).unwrap(),
            if present {
                "unwrap\nencrypt\nreadback\n"
            } else {
                "unwrap\nunwrap\n"
            }
        );
    }
}

#[cfg(unix)]
#[test]
fn f09_cache_mirror_skips_encryption_for_both_formats() {
    for hybrid in [false, true] {
        let f = cache_fixture(hybrid);
        let mirror = f.root.join("state/overlay");
        fs::create_dir_all(&mirror).unwrap();
        let path = f.cache_file("");
        let base = path.ancestors().nth(4).unwrap();
        fs::create_dir_all(base).unwrap();
        std::os::unix::fs::symlink(&mirror, base.join("shine")).unwrap();
        let out = f.cache_command().output().unwrap();
        assert!(
            out.status.success()
                && out.stdout == b"workspace\n"
                && String::from_utf8_lossy(&out.stderr).contains("read-only"),
            "{out:?}"
        );
        assert_eq!(
            fs::read_to_string(f.root.join("age-calls")).unwrap(),
            "decrypt\n"
        );
        assert!(!f.root.join("recipients").exists());
        assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
    }
}

const WORKSPACE_WRITES: &[&[&str]] = &[
    &["secret", "seal"],
    &["secret", "seal", "--file-group", "signing"],
    &["run"],
];

#[test]
fn f09_probe_write_paths_are_opt_in_for_each_fixture() {
    // Inject a parent environment without changing any parallel test's process.
    let f = Fixture::new();
    if std::env::var_os("SHINE_TEST_RECIPIENT_CHILD").is_some() {
        good(f.seal(&[]));
        let cache = cache_fixture(false);
        cache.cache_run();
        cache.cache_run();
        println!("sealed fixture");
        return;
    }
    let sink = f.root.join("unrelated-log");
    let existing = f.root.join("unrelated-file");
    let absent = f.root.join("unrelated-counter");
    fs::write(&existing, "untouched\n").unwrap();
    fs::write(&sink, "untouched\n").unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "f09_probe_write_paths_are_opt_in_for_each_fixture",
            "--nocapture",
        ])
        .env("SHINE_TEST_RECIPIENT_CHILD", "1")
        .env("PROBE_IDENTITY", &existing)
        .env("PROBE_RECIPIENTS", &sink)
        .env("PROBE_BACKEND_LOG", &sink)
        .env("PROBE_AGE_TRANSPORT", &sink)
        .env("PROBE_DECRYPT_LOG", &sink)
        .env("PROBE_MUTATE", &existing)
        .env("PROBE_FAIL_SECOND", &absent)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("sealed fixture"),
        "{out:?}"
    );
    good(out);
    assert_eq!(fs::read_to_string(sink).unwrap(), "untouched\n");
    assert_eq!(
        (fs::read_to_string(existing).unwrap(), absent.exists()),
        ("untouched\n".into(), false)
    );
}

fn seal_policy_races(group: bool) {
    let mut stale = Vec::new();
    for change in ["user", "project", "nearer", "workspace", "source", "caller"] {
        let owner = if change == "user" {
            ""
        } else {
            "gpg_recipients=['owner']"
        };
        let f = policy_fixture(owner, "");
        let root = f.root.join("nested");
        fs::create_dir_all(root.join(".secrets/test")).unwrap();
        for name in ["custom.toml", "values.toml", ".signing"] {
            fs::rename(f.root.join(name), root.join(name)).unwrap();
        }
        let cipher = root.join(".secrets/test/key.enc");
        fs::write(&cipher, "wQoDAAAAAAAAAAAB0gEB").unwrap();
        let destination = if group {
            cipher
        } else {
            root.join("values.toml")
        };
        let before = fs::read(&destination).unwrap();
        let mut cmd = f.policy_command(&["secret", "seal", "--workspace", "../nested/custom.toml"]);
        if group {
            cmd.args(["--file-group", "signing"]);
        }
        let edited = match change {
            "user" => f.root.join("state/config.toml"),
            "project" => f.root.join("shine.config.toml"),
            "nearer" => root.join("shine.config.toml"),
            "workspace" => root.join("custom.toml"),
            "source" => destination.clone(),
            "caller" => f.root.join("caller/shine.config.toml"),
            _ => unreachable!(),
        };
        let replacement = "gpg_recipients=['PRIVATE_EDIT_CANARY']\n";
        let out = f.during_seal(cmd, true, || fs::write(&edited, replacement).unwrap());
        assert_eq!(fs::read_to_string(&edited).unwrap(), replacement);
        assert_eq!(
            fs::read(root.join(".signing/key")).unwrap(),
            [0, 255, 10, 13, 128]
        );
        assert_eq!(
            fs::read_to_string(f.root.join("recipients")).unwrap(),
            if change == "user" {
                "gpg user\n"
            } else {
                "gpg owner\n"
            }
        );
        if change == "caller" {
            good(out);
            assert_ne!(fs::read(destination).unwrap(), before);
            continue;
        }
        if out.status.success() {
            stale.push(change);
            continue;
        }
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE_EDIT_CANARY"));
        if edited != destination {
            assert_eq!(fs::read(destination).unwrap(), before);
        }
    }
    assert!(stale.is_empty(), "published despite changes to {stale:?}");
}

#[test]
fn f09_ordinary_seal_rechecks_policy_before_publication() {
    seal_policy_races(false);
}

#[test]
fn f09_file_group_seal_rechecks_policy_before_publication() {
    seal_policy_races(true);
}

#[test]
fn f09_standalone_seal_detects_new_owner_or_workspace() {
    for name in ["shine.config.toml", "caller/shine.workspace.toml"] {
        let f = policy_fixture("", "");
        let source = f.root.join("values.toml");
        let before = fs::read(&source).unwrap();
        let cmd = f.policy_command(&["secret", "seal", "../values.toml"]);
        let out = f.during_seal(cmd, true, || {
            fs::write(f.root.join(name), "gpg_recipients=['other']").unwrap()
        });
        assert!(
            !out.status.success(),
            "{name} appeared during standalone seal"
        );
        assert_eq!(fs::read(source).unwrap(), before);
    }
}

#[cfg(unix)]
#[test]
fn f09_seal_rejects_retargeted_workspace_directories_and_replaced_locks() {
    use std::os::unix::fs::symlink;
    let mut stale = Vec::new();
    for group in [false, true] {
        for redirect in [false, true] {
            let f = policy_fixture("", "");
            let source = f.root.join("values.toml");
            let before = fs::read(&source).unwrap();
            let alias = f.root.join("caller/alias");
            symlink(&f.root, &alias).unwrap();
            let temp = f.root.join("temp");
            fs::create_dir(&temp).unwrap();
            let mut cmd = f.policy_command(&["secret", "seal", "--workspace", "alias/custom.toml"]);
            cmd.env("TMPDIR", &temp).env("PATH", &PROBE_BINARY.0);
            if group {
                cmd.args(["--file-group", "signing"]);
            }
            let out = f.during_seal(cmd, true, || {
                if redirect {
                    fs::remove_file(&alias).unwrap();
                    symlink(f.root.join("state"), &alias).unwrap();
                } else {
                    let path = if group {
                        let dir = temp.join(format!("shine-file-group-locks-{}", unsafe {
                            libc::geteuid()
                        }));
                        fs::read_dir(dir).unwrap().next().unwrap().unwrap().path()
                    } else {
                        f.root.join(".shine-seal.lock")
                    };
                    fs::rename(&path, temp.join("held")).unwrap();
                    fs::write(path, "replacement").unwrap();
                }
            });
            if out.status.success() {
                stale.push((group, redirect));
                continue;
            }
            assert_eq!(fs::read(source).unwrap(), before);
            assert!(!f.root.join(".secrets/test/key.enc").exists());
        }
    }
    assert!(
        stale.is_empty(),
        "published after (group, redirect): {stale:?}"
    );
}

#[test]
fn f09_seal_rechecks_hybrid_preference_and_reports_partial_progress() {
    for existed in [false, true] {
        let f = policy_fixture("", "");
        let local = f.root.join("shine.config.local.toml");
        if existed {
            fs::write(&local, "hybrid_decrypt_backend='age'").unwrap();
        }
        let first = f.root.join("first.toml");
        fs::write(&first, "version=1\n[plain]\nPUBLIC='keep'\n").unwrap();
        let ws = f.root.join("custom.toml");
        fs::write(
            &ws,
            fs::read_to_string(&ws)
                .unwrap()
                .replace("['values.toml']", "['first.toml','values.toml']"),
        )
        .unwrap();
        let last = f.root.join("values.toml");
        let data = hybrid_file_fixture(b"version=1\n[values]\nTOKEN='private'\n");
        let original = format!("version=1\n[secret]\nTOKEN=true\n[payload]\ndata='{data}'\n");
        fs::write(&last, &original).unwrap();
        let cmd = f.policy_command(&["secret", "seal", "--workspace", "../custom.toml"]);
        let out = f.during_seal(cmd, true, || {
            fs::write(&local, "hybrid_decrypt_backend='gpg'").unwrap()
        });
        error(out, "1 completed");
        assert!(fs::read_to_string(first).unwrap().contains("[payload]"));
        assert_eq!(fs::read_to_string(last).unwrap(), original);
        assert_eq!(
            fs::read_to_string(f.root.join("age-calls")).unwrap(),
            "unwrap\n"
        );
    }
}

impl Fixture {
    // Pause Git when key.enc exists alongside a synced staging file.
    fn seal_with_staging_probe(&self) -> Command {
        let dir = self.root.join(".secrets/test");
        let bin = self.root.join("git-bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(PROBE_BINARY.0.join(exe("probe")), bin.join(exe("git"))).unwrap();
        let mut cmd = self.seal_command();
        cmd.env(
            "PATH",
            std::env::join_paths([&bin, &PROBE_BINARY.0]).unwrap(),
        )
        .env(
            "PROBE_GIT_STDERR",
            "fatal: not a git repository (or any of the parent directories): .git\n",
        )
        .env("PROBE_GIT_STDOUT", "")
        .env("PROBE_GIT_EXIT", "128")
        .env("PROBE_GIT_STAGING", &dir);
        cmd
    }
}

#[test]
fn f09_file_group_seal_rechecks_after_staging_and_keeps_completed_files() {
    for changed in [
        "shine.workspace.toml",
        "shine.config.toml",
        "other/password",
    ] {
        let f = Fixture::new();
        let dir = f.root.join(".secrets/test");
        let cmd = f.seal_with_staging_probe();
        // The last Git check sees both the first publication and the second private stage.
        let out = f.during_seal(cmd, false, || {
            fs::write(f.root.join(changed), "concurrent edit").unwrap()
        });
        error(out, "1 completed");
        assert_eq!(
            fs::read_to_string(f.root.join(changed)).unwrap(),
            "concurrent edit"
        );
        assert!(dir.join("key.enc").is_file());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert!(f.root.join(".signing/key").exists() && f.root.join("other/password").exists());
    }
}

#[test]
fn f09_file_group_seal_preserves_old_cipher_on_in_place_stage_edit() {
    use std::io::{Seek, SeekFrom, Write};
    let f = Fixture::new();
    good(f.seal(&[]));
    let dir = f.root.join(".secrets/test");
    let second = dir.join("password.enc");
    let original = fs::read(&second).unwrap();
    fs::remove_file(dir.join("key.enc")).unwrap();
    // Exercise the last partial chunk as well as the first full read.
    let password = vec![42; 12_345];
    fs::write(f.root.join("other/password"), &password).unwrap();
    let out = f.during_seal(f.seal_with_staging_probe(), false, || {
        let stage = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".shine-cipher-")
            })
            .unwrap();
        let held = same_file::Handle::from_path(&stage).unwrap();
        let before = fs::read(&stage).unwrap();
        let mut edited = fs::OpenOptions::new().write(true).open(&stage).unwrap();
        edited.seek(SeekFrom::End(-1)).unwrap();
        edited.write_all(&[before[before.len() - 1] ^ 1]).unwrap();
        assert_eq!(held, same_file::Handle::from_path(&stage).unwrap());
        assert_eq!(before.len(), fs::read(&stage).unwrap().len());
    });
    assert_eq!(
        fs::read(&second).unwrap(),
        original,
        "old ciphertext overwritten: {out:?}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ciphertext staging file changed"),
        "{out:?}"
    );
    error(out, "1 completed");
    assert!(dir.join("key.enc").is_file());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        [0, 255, 10, 13, 128]
    );
    assert_eq!(fs::read(f.root.join("other/password")).unwrap(), password);
    good(f.seal(&[]));
    assert_ne!(fs::read(second).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn f09_file_group_seal_interrupt_stops_between_existing_ciphertexts() {
    let f = Fixture::new();
    good(f.seal(&[]));
    let dir = f.root.join(".secrets/test");
    let first = dir.join("key.enc");
    let second = dir.join("password.enc");
    let old_first = fs::read(&first).unwrap();
    let old_second = fs::read(&second).unwrap();
    fs::write(f.root.join(".signing/key"), b"new key").unwrap();
    fs::write(f.root.join("other/password"), b"new password").unwrap();
    let mut child = f.blocked(f.seal_with_staging_probe());
    f.await_export(&mut child);
    assert_eq!(fs::read(&first).unwrap(), old_first);
    // Signal only the CLI, leaving Git blocked until the test releases it.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    f.release_export();
    let out = child.wait_with_output().unwrap();
    assert_ne!(fs::read(first).unwrap(), old_first);
    assert_eq!(
        fs::read(second).unwrap(),
        old_second,
        "continued after SIGINT: {out:?}"
    );
    error(out, "file-group preparation interrupted");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    assert_eq!(fs::read(f.root.join(".signing/key")).unwrap(), b"new key");
    assert_eq!(
        fs::read(f.root.join("other/password")).unwrap(),
        b"new password"
    );
}

#[test]
fn f09_file_group_removal_rechecks_policy_after_verification() {
    let f = policy_fixture("", "");
    let cmd = f.policy_command(&[
        "secret",
        "seal",
        "--workspace",
        "../custom.toml",
        "--file-group",
        "signing",
        "--remove-plaintext",
    ]);
    let out = f.during_seal(cmd, false, || {
        fs::write(f.root.join("state/config.toml"), "gpg_recipients=['other']").unwrap()
    });
    assert!(!out.status.success(), "stale cleanup succeeded");
    assert!(f.root.join(".secrets/test/key.enc").is_file());
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        [0, 255, 10, 13, 128]
    );
    assert_eq!(
        fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
        "decrypt\n"
    );
}

#[test]
fn f09_file_group_removal_rejects_substituted_ciphertext_before_decrypting_it() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let f = Fixture::new();
    let second = f.root.join(".secrets/test/password.enc");
    let calls = f.root.join("decrypts");
    fs::write(&calls, "").unwrap();
    let mut cmd = f.seal_command();
    cmd.arg("--remove-plaintext")
        .env("PROBE_DECRYPT_LOG", &calls);
    let mut substituted = String::new();
    let out = f.during_seal(cmd, false, || {
        // Only the synthetic packet header differs. Both packets decrypt to the same bytes.
        let mut packet = B64.decode(fs::read(&second).unwrap()).unwrap();
        packet[5] ^= 1;
        substituted = B64.encode(packet);
        fs::write(&second, &substituted).unwrap();
    });
    assert!(!out.status.success(), "substitution accepted");
    assert_eq!(fs::read_to_string(calls).unwrap(), "decrypt\n");
    assert_eq!(fs::read_to_string(second).unwrap(), substituted);
    assert_eq!(
        fs::read(f.root.join(".signing/key")).unwrap(),
        [0, 255, 10, 13, 128]
    );
    assert_eq!(fs::read(f.root.join("other/password")).unwrap(), b"");
}

#[test]
fn f09_workspace_writes_inherit_only_the_selected_project_or_user() {
    let project = "secret_backend='gpg'\ngpg_recipients=['owner','backup']";
    let shared = "gpg_recipients=['team']";
    for (owner, workspace, flags, expected) in [
        ("", "", &[][..], "gpg user"),
        (project, "", &[], "gpg owner,backup"),
        (project, shared, &[], "gpg team"),
        (project, shared, &["-r", "one"], "gpg one"),
        (
            project,
            "backend='age'\nage_recipients=['age1team']",
            &[],
            "age age1team",
        ),
        (
            project,
            shared,
            &["--backend", "age", "-r", "age1one"],
            "age age1one",
        ),
    ] {
        for &args in WORKSPACE_WRITES {
            let run = args[0] == "run";
            if run && !flags.is_empty() {
                continue;
            }
            let f = policy_fixture(owner, workspace);
            let mut cmd = f.policy_command(args);
            cmd.args(["--workspace", "../custom.toml"]).args(flags);
            if run {
                cmd.args(["--with", "TOKEN=TEST_ALIAS", "--", "probe", "read-alias"]);
            }
            let output = cmd.output().unwrap();
            if run {
                assert_eq!(output.stdout, b"caller-value\n", "{output:?}");
                // Drop the explicit override so the child must see the cached
                // Workspace value. A write warning or source retry is not a hit.
                let age = f.root.join("age-calls");
                fs::write(&age, "").unwrap();
                let hit = f
                    .policy_command(&[
                        "run",
                        "--workspace",
                        "../custom.toml",
                        "--",
                        "probe",
                        "read-alias",
                    ])
                    .output()
                    .unwrap();
                assert_eq!(hit.stdout, b"workspace\n", "{hit:?}");
                good(hit);
                let calls = (
                    fs::read_to_string(&age).unwrap(),
                    fs::read_to_string(f.root.join("gpg-calls")).unwrap(),
                );
                let expected_calls = if expected.starts_with("age ") {
                    ("readback\n", "")
                } else {
                    ("", "decrypt\n")
                };
                assert_eq!((calls.0.as_str(), calls.1.as_str()), expected_calls);
            }
            good(output);
            assert_eq!(
                fs::read_to_string(f.root.join("recipients")).unwrap(),
                format!("{expected}\n"),
                "{args:?}"
            );
        }
    }
}

#[test]
fn f09_workspace_ignores_unneeded_caller_but_requires_valid_owner() {
    for &args in WORKSPACE_WRITES {
        for broken_owner in [false, true] {
            let f = policy_fixture("gpg_recipients=['owner']", "");
            let broken = if broken_owner {
                "shine.config.toml"
            } else {
                "caller/shine.config.toml"
            };
            fs::write(f.root.join(broken), "gpg_recipients='PRIVATE_CANARY'").unwrap();
            let mut cmd = f.policy_command(args);
            cmd.arg("--workspace").arg(f.root.join("custom.toml"));
            if args[0] == "run" {
                cmd.args(["--", "probe", "read-alias"]);
            }
            let out = cmd.output().unwrap();
            if broken_owner {
                assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE_CANARY"));
                error(out, "Failed to parse project config");
                assert!(!f.root.join("called").exists());
            } else {
                good(out);
                assert_eq!(
                    fs::read_to_string(f.root.join("recipients")).unwrap(),
                    "gpg owner\n"
                );
            }
        }
    }
}

#[test]
fn f09_workspace_hybrid_cannot_borrow_either_project_list() {
    for &args in WORKSPACE_WRITES {
        let f = policy_fixture(
            "age_recipients=['age1owner']\ngpg_recipients=['BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB']",
            "backend='hybrid'",
        );
        let mut cmd = f.policy_command(args);
        cmd.args(["--workspace", "../custom.toml"]);
        if args[0] == "run" {
            cmd.args(["--with", "TOKEN", "--", "probe", "read-alias"]);
        }
        error(cmd.output().unwrap(), "hybrid requires both workspace");
        assert!(!f.root.join("called").exists());
    }
}

#[test]
fn f09_standalone_seal_uses_source_parent_without_workspace_preferences() {
    let f = policy_fixture("gpg_recipients=['owner']", "");
    fs::write(f.root.join("shine.config.local.toml"), "invalid=[").unwrap();
    good(
        f.policy_command(&["secret", "seal", "../values.toml"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(f.root.join("recipients")).unwrap(),
        "gpg owner\n"
    );
}

#[test]
fn f14_workspace_without_with_keeps_gpg_independent_of_caller_identities() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    let f = cache_fixture(false);
    fs::write(
        f.root.join("caller/shine.config.toml"),
        "age_identities=[]\ngpg_recipients='unused'",
    )
    .unwrap();
    let data = B64.encode(
        [
            &[0; 19][..],
            b"version=1\n[values]\nTEST_ALIAS='workspace'\n",
        ]
        .concat(),
    );
    fs::write(
        f.root.join("values.toml"),
        format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{data}'\n"),
    )
    .unwrap();
    f.cache_run();
    assert_eq!(
        fs::read_to_string(f.root.join("recipients")).unwrap(),
        "gpg owner\n"
    );
}

#[test]
fn f14_workspace_without_with_reviews_the_caller_before_decryption() {
    let f = policy_fixture("", "backend='age'\nage_recipients=['age1team']");
    let identity = f.root.join("state/user.key");
    fs::rename(f.root.join("state/age/identity.txt"), &identity).unwrap();
    let same = format!(
        "age_identity={}\n",
        toml::Value::try_from(&identity).unwrap()
    );
    fs::write(
        f.root.join("state/config.toml"),
        format!("schema_version=3\n{same}"),
    )
    .unwrap();
    let caller = f.root.join("caller/shine.config.toml");
    let source = f.root.join("values.toml");
    let original = fs::read(&source).unwrap();
    let log = f.root.join("called");
    let child = f.root.join("caller/child-started");
    let run = |args: &[&str]| {
        f.policy_command(args)
            .env("PROBE_IDENTITY", &identity)
            .output()
            .unwrap()
    };
    let explicit = [
        "run",
        "--workspace",
        "../custom.toml",
        "--",
        "probe",
        "read-alias",
    ];
    for warm in [false, true] {
        if warm {
            fs::write(&caller, format!("{same}gpg_recipients='unused'")).unwrap();
            good(run(&explicit));
            assert!(f.cache_file("").is_file());
            fs::remove_file(&log).unwrap();
            fs::remove_file(&child).unwrap();
        }
        fs::write(
            &caller,
            if warm {
                "age_identity='old'"
            } else {
                "age_identities=[]"
            },
        )
        .unwrap();
        for args in [
            explicit.as_slice(),
            &["secret", "seal", "--workspace", "../custom.toml"],
            &[
                "workspace",
                "export",
                "--workspace",
                "../custom.toml",
                "--format",
                "dotenv",
                "--mode",
                "test",
                "--include-secrets",
                "--output",
                "out.env",
            ],
            &[
                "secret",
                "seal",
                "--workspace",
                "../custom.toml",
                "--file-group",
                "signing",
                "--remove-plaintext",
            ],
        ] {
            let out = run(args);
            assert!(
                !log.exists() && !child.exists(),
                "{args:?} warm={warm}: {out:?}"
            );
            error(out, "legacy project identity settings");
            assert_eq!(fs::read(&source).unwrap(), original);
            assert!(!f.root.join("caller/out.env").exists());
            assert!(!f.root.join(".secrets/test/key.enc").exists());
        }
    }
    fs::rename(
        f.root.join("custom.toml"),
        f.root.join("shine.workspace.toml"),
    )
    .unwrap();
    error(
        run(&["run", "--", "probe", "read-alias"]),
        "legacy project identity settings",
    );
    assert!(!log.exists() && !child.exists());
}

#[test]
fn f09_workspace_reviews_the_owner_and_explicit_execution_project_before_tools() {
    for (owner, caller) in [
        ("age_identity='old'", "[env]\nTOKEN='x'"),
        ("", "age_identity='old'\n[env]\nTOKEN='x'"),
    ] {
        let f = policy_fixture(owner, "");
        fs::write(f.root.join("caller/shine.config.toml"), caller).unwrap();
        let out = f
            .policy_command(&[
                "run",
                "--workspace",
                "../custom.toml",
                "--with",
                "TOKEN",
                "--",
                "probe",
                "read-alias",
            ])
            .output()
            .unwrap();
        error(out, "legacy project identity settings");
        assert!(!f.root.join("called").exists());
    }
}

#[test]
fn f09_file_group_with_uses_user_preference_and_caller_value() {
    let f = policy_fixture("[env]\nTOKEN='wrong'", "");
    let order = f.root.join("decrypt-order");
    fs::write(&order, "").unwrap();
    fs::write(
        f.root.join("caller/shine.config.toml"),
        format!(
            "[env]\nTOKEN_SECRET='{}'",
            hybrid_file_fixture(b"caller-value")
        ),
    )
    .unwrap();
    fs::write(
        f.root.join("shine.config.local.toml"),
        "hybrid_decrypt_backend='gpg'",
    )
    .unwrap();
    fs::create_dir_all(f.root.join(".secrets/test")).unwrap();
    fs::remove_file(f.root.join(".signing/key")).unwrap();
    fs::write(
        f.root.join(".secrets/test/key.enc"),
        hybrid_file_fixture(b"file"),
    )
    .unwrap();
    fs::write(
        f.root.join("values.toml"),
        "version=1\n[plain]\nTEST_ALIAS='workspace'\n",
    )
    .unwrap();
    let out = f
        .policy_command(&[
            "run",
            "--workspace",
            "../custom.toml",
            "--file-group",
            "signing",
            "--with",
            "TOKEN=TEST_ALIAS",
            "--",
            "probe",
            "read-alias",
        ])
        .env("PROBE_DECRYPT_LOG", &order)
        .env("PROBE_AGE_TRANSPORT", &order)
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"caller-value\n", "{out:?}");
    good(out);
    // The GPG file decrypt must precede the explicit mapping's age unwrap.
    assert_eq!(fs::read_to_string(order).unwrap(), "decrypt\nunwrap\n");
    assert_eq!(
        fs::read_to_string(f.root.join("recipients")).unwrap(),
        "gpg user\n"
    );
}

#[test]
fn f08_workspace_decrypts_with_runtime_identity_on_miss_hit_export_and_reseal() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    for hybrid in [false, true] {
        let f = Fixture::new();
        let identity = f.runtime_identity();
        let payload = b"version=1\n[values]\nTEST_ALIAS='synthetic'\n";
        let data = if hybrid {
            hybrid_file_fixture(payload)
        } else {
            format!(
                "age:{}",
                B64.encode([b"age-encryption.org/v1\n".as_slice(), payload].concat())
            )
        };
        fs::write(
            f.root.join("values.toml"),
            format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{data}'\n"),
        )
        .unwrap();
        fs::write(
            f.root.join("shine.workspace.toml"),
            concat!(
                "version=2\n[env]\ndefault_mode='test'\nfiles=['values.toml']\n",
                "[env.encryption]\nbackend='age'\nage_recipients=['age1fixture']\n",
            ),
        )
        .unwrap();
        // Give automatic selection exactly one available backend.
        let bin = f.root.join("tools");
        fs::create_dir(&bin).unwrap();
        for name in ["age", "age-plugin-phone", "probe"] {
            fs::copy(PROBE_BINARY.0.join(exe(name)), bin.join(exe(name))).unwrap();
        }
        let home = f.root.join("home");
        for dir in ["AppData/Local", "AppData/Roaming"] {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        let log = f.root.join("age-calls");
        let command = |args: &[&str]| {
            let mut cmd = f.command();
            cmd.env("PATH", &bin)
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("APPDATA", home.join("AppData/Roaming"))
                .env("LOCALAPPDATA", home.join("AppData/Local"))
                .env("XDG_CACHE_HOME", home.join("cache"))
                .env_remove("SUDO_USER")
                .env_remove("TEST_ALIAS")
                .env("PROBE_IDENTITY", &identity)
                .env("PROBE_AGE_TRANSPORT", &log)
                .args(args);
            cmd
        };
        let check = |args: &[&str], expected: &str| {
            fs::write(&log, "").unwrap();
            let out = command(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            assert_eq!(
                fs::read_to_string(&log).unwrap(),
                expected,
                "{args:?}: {out:?}"
            );
            out.stdout
        };
        let run = ["env", "run", "--", "probe", "read-alias"];
        let first = if hybrid {
            "unwrap\nencrypt\n"
        } else {
            "decrypt\nencrypt\n"
        };
        assert_eq!(check(&run, first), b"synthetic\n");
        assert_eq!(check(&run, "readback\n"), b"synthetic\n");
        // A warm cache must not bypass a newly required review or try the source on refusal.
        let config = f.root.join("state/config.toml");
        let user = fs::read(&config).unwrap();
        fs::write(
            &config,
            "schema_version=3\nage_identity='age/identity.txt'\n",
        )
        .unwrap();
        let child = f.root.join("child-started");
        fs::remove_file(&child).unwrap();
        fs::remove_file(&log).unwrap();
        let rejected = command(&run)
            .env("PROBE_BACKEND_LOG", &log)
            .output()
            .unwrap();
        error(rejected, "confirmation requires a terminal");
        assert!(!log.exists() && !child.exists());
        fs::write(config, user).unwrap();
        check(
            &[
                "env",
                "workspace",
                "export",
                "--format",
                "dotenv",
                "--mode",
                "test",
                "--include-secrets",
                "--output",
                "out.env",
            ],
            if hybrid { "unwrap\n" } else { "decrypt\n" },
        );
        assert!(
            fs::read_to_string(f.root.join("out.env"))
                .unwrap()
                .contains("synthetic")
        );
        if !hybrid {
            check(&["env", "secret", "seal"], "decrypt\nencrypt\n");
        }
    }
}

#[test]
fn f08_file_groups_read_back_with_runtime_identity_before_plaintext_removal() {
    let f = Fixture::new();
    let identity = f.runtime_identity();
    let log = f.root.join("age-calls");
    let workspace = f.root.join("shine.workspace.toml");
    let text = fs::read_to_string(&workspace).unwrap();
    fs::write(
        workspace,
        text.replace(
            "backend='gpg'\ngpg_recipients=['test']",
            "backend='age'\nage_recipients=['age1fixture']",
        ),
    )
    .unwrap();
    let mut seal = f.seal_command();
    seal.arg("--remove-plaintext");
    for (mut cmd, expected) in [
        (seal, "encrypt\nencrypt\nreadback\nreadback\n"),
        (f.run("check"), "readback\nreadback\n"),
        (f.export(), "readback\nreadback\n"),
    ] {
        fs::write(&log, "").unwrap();
        good(
            cmd.env("PROBE_IDENTITY", &identity)
                .env("PROBE_AGE_TRANSPORT", &log)
                .output()
                .unwrap(),
        );
        assert_eq!(fs::read_to_string(&log).unwrap(), expected);
    }
    f.assert_exported_files();
}

fn hybrid_group_fixture() -> (Fixture, PathBuf) {
    let f = policy_fixture("", "age_recipients=['age1workspace']");
    fs::write(f.root.join("state/config.toml"), "schema_version=3\n").unwrap();
    fs::create_dir_all(f.root.join(".secrets/test")).unwrap();
    fs::remove_file(f.root.join(".signing/key")).unwrap();
    fs::write(
        f.root.join(".secrets/test/key.enc"),
        hybrid_file_fixture(b"file"),
    )
    .unwrap();
    let age_only = f.root.join("tools");
    fs::create_dir(&age_only).unwrap();
    for name in ["age", "age-plugin-phone", "probe"] {
        fs::copy(PROBE_BINARY.0.join(exe(name)), age_only.join(exe(name))).unwrap();
    }
    (f, age_only)
}

fn run_hybrid_group(f: &Fixture, bin: &std::path::Path, action: &str) -> Output {
    f.policy_command(&[
        "run",
        "--workspace",
        "../custom.toml",
        "--file-group",
        "signing",
        "--",
        "probe",
        action,
    ])
    .env("PATH", bin)
    .env("PROBE_IDENTITY", f.root.join("state/age/identity.txt"))
    .output()
    .unwrap()
}

#[test]
fn f09_hybrid_file_group_checks_missing_sources_before_selection() {
    let (f, age_only) = hybrid_group_fixture();
    let target = f.root.join(".signing/key");
    let cipher = f.root.join(".secrets/test/key.enc");
    let original = fs::read(&cipher).unwrap();
    let workspace = f.root.join("custom.toml");
    let template = fs::read_to_string(&workspace).unwrap();
    let layers = template.replace("['values.toml']", "['missing.toml','env.{mode}.toml']");
    let calls = f.root.join("called");
    let child = f.root.join("caller/child-started");
    let hybrid = layers.replace(
        "[env.encryption]",
        &format!("[env.encryption]\nbackend='hybrid'\ngpg_recipients=['{CACHE_GPG}']"),
    );
    for policy in [&layers, &hybrid] {
        fs::write(&workspace, policy).unwrap();
        for bin in [&age_only, &PROBE_BINARY.0] {
            let out = run_hybrid_group(&f, bin, "read-alias");
            assert!(!calls.exists() && out.stdout.is_empty(), "{out:?}");
            error(out, "none of the configured environment source files exist");
            assert!(!child.exists() && !target.exists());
            assert_eq!(fs::read(&cipher).unwrap(), original);
        }
    }
    // A preview uses only the file mappings, even with no available environment layers.
    let preview = f
        .policy_command(&[
            "run",
            "--workspace",
            "../custom.toml",
            "--file-group",
            "signing",
            "--dry-run",
            "--",
            "never-run",
        ])
        .output()
        .unwrap();
    good(preview);
    assert!(!calls.exists() && !target.exists());

    // A single present layer is sufficient, even without any encrypted payload.
    fs::write(
        f.root.join("env.test.toml"),
        "[plain]\nTEST_ALIAS='public'\n",
    )
    .unwrap();
    for policy in [&layers, &hybrid] {
        fs::write(&workspace, policy).unwrap();
        let out = run_hybrid_group(&f, &age_only, "read-alias");
        assert_eq!(out.stdout, b"public\n", "{out:?}");
        good(out);
        assert!(child.exists() && !target.exists());
        fs::remove_file(&child).unwrap();
    }
    for files in ["", "files=[]"] {
        fs::write(&workspace, template.replace("files=['values.toml']", files)).unwrap();
        let out = run_hybrid_group(&f, &age_only, "output");
        assert_eq!(out.stdout, [0, 255, 10, 13, 128], "{out:?}");
        good(out);
        assert!(!target.exists());
    }
}

#[test]
fn f09_hybrid_file_group_checks_environment_before_auto_selection() {
    let (f, age_only) = hybrid_group_fixture();
    let cipher = f.root.join(".secrets/test/key.enc");
    let original = fs::read_to_string(&cipher).unwrap();
    let source = f.root.join("values.toml");
    let ordinary = fs::read(&source).unwrap();
    let log = f.root.join("called");
    let child = f.root.join("caller/child-started");
    let run = |path: &std::path::Path| run_hybrid_group(&f, path, "read-alias");
    let write_source = |data: &str| {
        fs::write(
            &source,
            format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{data}'\n"),
        )
        .unwrap();
    };
    let reject = |bin: &std::path::Path, reason: &str| {
        let before = fs::read(&source).unwrap();
        let out = run(bin);
        assert!(
            !log.exists(),
            "unexpected calls: {:?}, {out:?}",
            fs::read_to_string(&log)
        );
        error(out, reason);
        assert!(!child.exists() && !f.root.join(".signing/key").exists());
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(fs::read_to_string(&cipher).unwrap(), original);
    };
    write_source("hybrid:AA==");
    reject(&age_only, "truncated hybrid envelope");
    reject(&PROBE_BINARY.0, "truncated hybrid envelope");
    fs::write(&source, "[secret]\nTEST_ALIAS='pending'\n").unwrap();
    reject(&PROBE_BINARY.0, "not sealed");

    // An ordinary age source must not decrypt before the file backend is decided.
    fs::write(&source, ordinary).unwrap();
    error(run(&PROBE_BINARY.0), "both hybrid backends are available");
    assert_eq!(fs::read_to_string(&log).unwrap(), "age version\n");
    assert!(!child.exists() && !f.root.join(".signing/key").exists());
    write_source(&hybrid_file_fixture(
        b"version=1\n[values]\nTEST_ALIAS='workspace'\n",
    ));
    let actions = f.root.join("age-calls");
    for (cache, expected) in [
        ("age version\nage encrypt\n", "unwrap\nencrypt\nunwrap\n"),
        ("", "readback\nunwrap\n"),
    ] {
        fs::write(&log, "").unwrap();
        fs::write(&actions, "").unwrap();
        let out = run(&age_only);
        assert_eq!(out.stdout, b"workspace\n", "{out:?}");
        good(out);
        // One candidate check, then each tool invocation checks its executable.
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            format!("age version\nage version\nage decrypt\n{cache}age version\nage decrypt\n")
        );
        assert_eq!(fs::read_to_string(&actions).unwrap(), expected);
        assert!(child.exists() && !f.root.join(".signing/key").exists());
        fs::remove_file(&child).unwrap();
    }
}

#[test]
fn f08_hybrid_auto_selection_checks_temp_before_any_backend_probe() {
    for files in [false, true] {
        let f = Fixture::sealed();
        f.runtime_identity();
        let mirror = f.root.join("state/overlay");
        fs::create_dir(&mirror).unwrap();
        let log = f.root.join("backend");
        let mut command = if files {
            fs::write(
                f.root.join(".secrets/test/key.enc"),
                hybrid_file_fixture(b"key"),
            )
            .unwrap();
            f.export()
        } else {
            fs::write(
                f.root.join("shine.workspace.toml"),
                "version=2\n[env]\nfiles=['values.toml']\n",
            )
            .unwrap();
            let data = hybrid_file_fixture(b"version=1\n[values]\nTEST_ALIAS='synthetic'\n");
            fs::write(
                f.root.join("values.toml"),
                format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{data}'\n"),
            )
            .unwrap();
            let mut command = f.command();
            command.args(["env", "run", "--mode", "test", "--", "probe", "read-alias"]);
            command
        };
        let out = command
            .env("PROBE_BACKEND_LOG", &log)
            .env("TMPDIR", &mirror)
            .env("TMP", &mirror)
            .env("TEMP", &mirror)
            .output()
            .unwrap();
        assert!(!log.exists(), "files={files}: {out:?}");
        error(out, "read-only");
        assert!(!f.root.join("child-started").exists());
        f.assert_plaintext_dirs_absent();
        assert_eq!(fs::read_dir(&mirror).unwrap().count(), 0);
    }
}

#[test]
fn file_export_hybrid_honors_local_preference_and_never_falls_back_on_failure() {
    for fail in [false, true] {
        let f = Fixture::sealed();
        fs::write(
            f.root.join("state/config.toml"),
            "schema_version=3\nhybrid_decrypt_backend='age'\n",
        )
        .unwrap();
        fs::write(
            f.root.join("shine.config.local.toml"),
            "hybrid_decrypt_backend='gpg'\n",
        )
        .unwrap();
        for (name, plain) in [("key", &[0, 255, 10, 13, 128][..]), ("password", &[][..])] {
            fs::write(
                f.root.join(format!(".secrets/test/{name}.enc")),
                hybrid_file_fixture(plain),
            )
            .unwrap();
        }
        let mut cmd = f.export();
        if fail {
            cmd.env("PROBE_FAIL_DECRYPT", "1");
        }
        let output = cmd.output().unwrap();
        assert!(!String::from_utf8_lossy(&output.stderr).contains("must-not-leak-plaintext"));
        if fail {
            error(output, "file decryption failed");
            f.assert_plaintext_dirs_absent();
        } else {
            good(output);
            f.assert_exported_files();
        }
    }
}

#[test]
fn file_export_concurrent_invocations_have_one_successful_owner() {
    let f = Fixture::sealed();
    let mut first = f.blocked_export();
    f.await_export(&mut first);
    error(
        f.export().output().unwrap(),
        "another Shine file-group operation is active",
    );
    f.release_export();
    good(first.wait_with_output().unwrap());
    error(
        f.export().output().unwrap(),
        "plaintext target already exists",
    );
    f.assert_exported_files();
}

#[test]
fn stage3_app_reviews_all_selected_modes_before_local_decryption() {
    use base64::Engine;
    let f = Fixture::sealed();
    #[cfg(unix)]
    let f = {
        let mut fixture = f;
        fixture.root = fixture.root.canonicalize().unwrap();
        fixture
    };
    let app = f.root.join("state/presets/app/demo");
    fs::create_dir_all(&app).unwrap();
    let home = f.root.join("home");
    fs::create_dir_all(home.join("AppData/Roaming")).unwrap();
    fs::create_dir_all(home.join("AppData/Local")).unwrap();
    fs::write(
        f.root.join("state/config.toml"),
        "schema_version=3\nage_identity='legacy'\n",
    )
    .unwrap();
    let manifest = "metadata_schema_version=3\ndest='~/service'\n[[secret_files]]\nworkspace='shine.workspace.toml'\nfile_group='keys'\nmode='a'\nauto_decrypt=true\n[[secret_files]]\nworkspace='shine.workspace.toml'\nfile_group='keys'\nmode='b'\nauto_decrypt=true\n";
    fs::write(app.join("shine.toml"), manifest).unwrap();
    fs::write(app.join("shine.workspace.toml"),"version=3\n[env]\nmodes=['a','b']\n[[file_groups.keys.files]]\nsource='{mode}.enc'\ntarget='{mode}.txt'\n").unwrap();
    fs::copy(f.root.join(".secrets/test/key.enc"), app.join("a.enc")).unwrap();
    fs::write(
        app.join("b.enc"),
        format!(
            "age:{}",
            base64::engine::general_purpose::STANDARD.encode(b"age-encryption.org/v1\nfixture")
        ),
    )
    .unwrap();
    let log = f.root.join("calls");
    let identity = f.runtime_identity();
    let run = || {
        f.command()
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env_remove("SUDO_USER")
            .env_remove("SHINE_PRESETS")
            .env_remove("SHINE_SSH_SESSION")
            .env_remove("SHINE_SSH_TOKEN")
            .env_remove("SHINE_SSH_REMOTE_SOCK")
            .env("PROBE_BACKEND_LOG", &log)
            .env("PROBE_IDENTITY", &identity)
            .args(["app", "install", "demo", "--yes"])
            .output()
            .unwrap()
    };
    let out = run();
    assert!(
        !out.status.success()
            && !log.exists()
            && String::from_utf8_lossy(&out.stderr).contains("absolute user path"),
        "{out:?}"
    );
    assert!(!home.join("service/a.txt").exists() && !home.join("service/b.txt").exists());
    fs::write(
        app.join("shine.toml"),
        manifest.replace(
            "mode='b'\nauto_decrypt=true",
            "mode='b'\nauto_decrypt=false",
        ),
    )
    .unwrap();
    good(run());
    assert!(
        log.exists() && home.join("service/a.txt").exists() && !home.join("service/b.txt").exists()
    );
    fs::write(f.root.join("state/config.toml"), "schema_version=3\n").unwrap();
    fs::write(app.join("shine.toml"), manifest).unwrap();
    good(run());
    assert_eq!(
        fs::read(home.join("service/b.txt")).unwrap(),
        [0, 255, 10, 13, 128]
    );
}

#[cfg(windows)]
#[test]
fn stage36_unresolved_windows_identity_cannot_fall_back_from_age_cache() {
    use base64::Engine;
    let f = Fixture::new();
    let home = f.root.join("home");
    let local = home.join("AppData/Local");
    let roaming = home.join("AppData/Roaming");
    fs::create_dir_all(&local).unwrap();
    fs::create_dir_all(&roaming).unwrap();
    let log = f.root.join("backend");
    let child = f.root.join("child-started");
    fs::write(f.root.join("shine.workspace.toml"),"version=2\n[env]\nfiles=['values.toml']\n[env.encryption]\nbackend='gpg'\ngpg_recipients=['test']\n").unwrap();
    let payload = base64::engine::general_purpose::STANDARD.encode(
        [
            &[0; 19][..],
            b"version=1\n[values]\nTEST_ALIAS='synthetic'\n",
        ]
        .concat(),
    );
    fs::write(
        f.root.join("values.toml"),
        format!("version=1\n[secret]\nTEST_ALIAS=true\n[payload]\ndata='{payload}'\n"),
    )
    .unwrap();
    let run = || {
        f.command()
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", &roaming)
            .env("LOCALAPPDATA", &local)
            .env("PROBE_BACKEND_LOG", &log)
            .args(["env", "run", "--mode", "test", "--", "probe", "read-alias"])
            .output()
            .unwrap()
    };
    let config = f.root.join("state/config.toml");
    let mut failures = Vec::new();
    for path in [r"D:secret", r"\secret"] {
        fs::write(
            &config,
            format!("schema_version=3\nage_identity='{path}'\n"),
        )
        .unwrap();
        let warm = run();
        assert!(
            warm.status.success() && log.exists() && child.exists(),
            "{warm:?}"
        );
        let id = shine_core::digest::sha256_hex(
            f.root
                .canonicalize()
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        );
        let cache = local.join("shine/projects").join(id).join("env-test.toml");
        let mut doc: toml::Value = toml::from_str(&fs::read_to_string(&cache).unwrap()).unwrap();
        doc["modes"]["test"]["data"] = "age:YQ==".into();
        let before = toml::to_string(&doc).unwrap();
        fs::write(&cache, &before).unwrap();
        fs::remove_file(&log).unwrap();
        fs::remove_file(&child).unwrap();
        let out = run();
        if out.status.success()
            || log.exists()
            || child.exists()
            || !out.stdout.is_empty()
            || !String::from_utf8_lossy(&out.stderr).contains("absolute user path")
            || fs::read_to_string(&cache).unwrap() != before
        {
            failures.push(format!(
                "{path}: {out:?}, backend={}, child={}",
                log.exists(),
                child.exists()
            ));
        }
        fs::write(&cache, "broken=[").unwrap();
        let fallback = run();
        assert!(
            fallback.status.success()
                && String::from_utf8_lossy(&fallback.stderr).contains("ignoring unreadable"),
            "{fallback:?}"
        );
        fs::remove_file(&cache).unwrap();
        fs::remove_file(&log).unwrap();
        fs::remove_file(&child).unwrap();
    }
    assert!(failures.is_empty(), "{failures:?}");
}
