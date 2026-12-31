//! Env layering and directed writes through the real CLI, with isolated roots.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("shine-env-layers-{}", uuid::Uuid::new_v4()));
        for path in [
            "outside",
            "project/child",
            "overlay",
            "state",
            "home",
            "home/AppData/Roaming",
            "home/AppData/Local",
            "tools",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        Self(root)
    }
    fn write(&self, path: &str, text: &str) {
        fs::write(self.0.join(path), text).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }
    fn command(&self, project: bool) -> Command {
        self.command_from(Path::new(env!("CARGO_BIN_EXE_shine")), project)
    }
    fn command_from(&self, binary: &Path, project: bool) -> Command {
        let mut cmd = Command::new(binary);
        cmd.current_dir(
            self.0
                .join(if project { "project/child" } else { "outside" }),
        )
        .env("HOME", self.0.join("home"))
        .env("USERPROFILE", self.0.join("home"))
        .env("APPDATA", self.0.join("home/AppData/Roaming"))
        .env("LOCALAPPDATA", self.0.join("home/AppData/Local"))
        .env_remove("SUDO_USER")
        .env_remove("SHINE_PRESETS")
        .env_remove("SHINE_CONFIG_DIR")
        .env_remove("SHINE_TEST_ENCRYPT_LOG")
        .arg("--config-dir")
        .arg(self.0.join("state"));
        cmd
    }
    fn run(&self, project: bool, args: &[&str]) -> Output {
        self.command(project)
            .arg("env")
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, project: bool, args: &[&str]) -> String {
        let out = self.run(project, args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
    #[track_caller]
    fn quiet_stdout(&self, project: bool, args: &[&str]) -> String {
        let output = self.run(project, args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn fail(&self, project: bool, args: &[&str], message: &str) {
        let out = self.run(project, args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{out:?}"
        );
    }
    fn write_shell_token(&self, shell: &str, value: &str) -> Vec<u8> {
        self.write(
            "state/config.toml",
            &format!(
                "schema_version = 3\nshell_type = '{shell}'\n[env]\nTOKEN = {}\n",
                toml::Value::String(value.into())
            ),
        );
        fs::read(self.0.join("state/config.toml")).unwrap()
    }

    fn layers(&self) {
        self.write("state/config.toml", "# global comment\npresets_overlay_dir = '../overlay'\n[env]\nHTTP_PROXY_PORT = { value = 'global-config', description = 'global description' }\n");
        self.write(
            "overlay/shine.env.toml",
            "HTTP_PROXY_PORT = { value = 'overlay', description = 'overlay description' }\n",
        );
        self.write("state/shine.env.toml", "HTTP_PROXY_PORT = 'global-env'\n");
        self.write(
            "project/shine.config.toml",
            "# project comment\n[env]\nHTTP_PROXY_PORT = { value = 'project-config' }\n",
        );
        self.write(
            "project/shine.env.toml",
            "HTTP_PROXY_PORT = 'project-env'\n",
        );
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn output_path_fixture() -> Fixture {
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

#[track_caller]
fn assert_display_path(text: &str) {
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    if cfg!(unix) {
        assert!(
            text.contains("display\\nFORGED=path\\r\\t\\u{1b}\\literal中文"),
            "{text:?}"
        );
    }
}

#[test]
fn proxy_uninstall_omits_invalid_manifest_contents_without_mutating_rules_or_launchers() {
    let f = Fixture::new();
    let config = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\n";
    f.write("state/config.toml", config);
    fs::create_dir_all(f.0.join("state/bin")).unwrap();
    f.write("state/bin/demo", "# shine-env-proxy original\n");
    for contents in [
        "entries='PROXY_DOCUMENT_CANARY'\n",
        "unknown='PROXY_DOCUMENT_CANARY' invalid\n",
        "format='PROXY_DOCUMENT_CANARY'\n[entries]\n",
    ] {
        f.write("state/proxy-manifest.toml", contents);
        let out = f.run(false, &["proxy", "uninstall", "demo"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(!error.contains("PROXY_DOCUMENT_CANARY"), "{error}");
        assert!(
            error.contains("parsing ") && error.contains("proxy-manifest.toml"),
            "{error}"
        );
        assert_eq!(f.read("state/config.toml"), config);
        assert_eq!(f.read("state/proxy-manifest.toml"), contents);
        assert_eq!(f.read("state/bin/demo"), "# shine-env-proxy original\n");
    }
}

#[test]
fn workspace_mirror_preflight_precedes_seal_lock_and_all_source_edits() {
    let f = Fixture::new();
    let mirror = f.0.join("state/overlay");
    fs::create_dir_all(&mirror).unwrap();
    let plain = "[plain]\nMARK='before'\n";
    f.write("state/overlay/local.toml", plain);
    f.write("base.toml", plain);
    f.write(
        "shine.workspace.toml",
        "[env]\nfiles=['base.toml','state/overlay/local.toml']\n",
    );
    for args in [
        &["env", "secret", "seal"][..],
        &["env", "secret", "seal", "state/overlay/local.toml"],
    ] {
        let out = f
            .command(false)
            .current_dir(&f.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("read-only"),
            "{out:?}"
        );
        assert!(!f.0.join(".shine-seal.lock").exists());
        assert_eq!(f.read("base.toml"), plain);
        assert_eq!(f.read("state/overlay/local.toml"), plain);
    }
    fs::remove_file(f.0.join("shine.workspace.toml")).unwrap();
    let out = f
        .command(false)
        .current_dir(&mirror)
        .args(["env", "secret", "seal", "local.toml"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("read-only"),
        "{out:?}"
    );
    assert_eq!(fs::read_dir(mirror).unwrap().count(), 1);
}

const SEAL_AGE: &str = "backend='age'\nage_recipients=['age1test']\n";
const SEAL_HYBRID: &str = "backend='hybrid'\nage_recipients=['age1test']\ngpg_recipients=['AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA']\n";

fn seal_fixture(policy: &str, source: &str) -> Fixture {
    let f = Fixture::new();
    fake_encryption_tools(&f);
    f.write("state/config.toml", "schema_version=3\n");
    f.write(
        "outside/shine.workspace.toml",
        &format!("[env]\nfiles=['first.toml','last.toml']\n[env.encryption]\n{policy}"),
    );
    f.write("outside/last.toml", source);
    f
}

fn ordinary_seal(f: &Fixture) -> Command {
    let mut command = f.command(false);
    command
        .env("PATH", f.0.join("tools"))
        .env("SHINE_TEST_ENCRYPT_LOG", "seal")
        .args(["env", "secret", "seal"]);
    command
}

fn old_source() -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let data = STANDARD.encode("version=1\n[values]\nTOKEN='OLD_CANARY'\n");
    format!("[secret]\nTOKEN=true\nNEW='NEW_CANARY'\n[payload]\ndata='{data}'\n")
}

fn seal_with_mirror_temp(f: &Fixture) -> Command {
    let mirror = f.0.join("state/overlay");
    fs::create_dir(&mirror).unwrap();
    let mut cmd = ordinary_seal(f);
    cmd.env("TMPDIR", &mirror)
        .env("TMP", &mirror)
        .env("TEMP", &mirror);
    cmd
}

#[test]
fn f09_seal_mirror_temp_rejects_before_recipient_probes_or_first_write() {
    let source = old_source();
    for policy in [SEAL_AGE, SEAL_HYBRID, "gpg_recipients=['test']\n"] {
        let f = seal_fixture(policy, &source);
        f.write("outside/first.toml", PLAIN_SOURCE);
        let out = seal_with_mirror_temp(&f).output().unwrap();
        assert!(!f.0.join("calls").exists(), "{policy}: {}", f.read("calls"));
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("read-only"),
            "{out:?}"
        );
        assert!(!contains_plaintext(&out));
        assert!(!f.0.join("outside/.shine-seal.lock").exists());
        assert_eq!(f.read("outside/first.toml"), PLAIN_SOURCE);
        assert_eq!(f.read("outside/last.toml"), source);
        assert_eq!(fs::read_dir(f.0.join("state/overlay")).unwrap().count(), 0);
    }
}

#[test]
fn f09_seal_standalone_checks_temp_only_for_existing_payloads() {
    let source = old_source();
    let f = seal_fixture("", &source);
    fs::remove_file(f.0.join("outside/shine.workspace.toml")).unwrap();
    let mut cmd = seal_with_mirror_temp(&f);
    #[cfg(unix)]
    {
        let alias = f.0.join("alias");
        std::os::unix::fs::symlink(f.0.join("state/overlay"), &alias).unwrap();
        cmd.env("TMPDIR", alias);
    }
    cmd.args(["last.toml", "--backend", "age", "-r", "age1test"]);
    let out = cmd.output().unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("read-only"),
        "{out:?}"
    );
    assert!(!f.0.join("calls").exists());
    assert!(!f.0.join("outside/.shine-seal.lock").exists());
    assert_eq!(f.read("outside/last.toml"), source);

    f.write(
        "outside/last.toml",
        "[secret]\nTOKEN='NEW_CANARY'\n[payload]\ndata='  '\n",
    );
    let out = cmd.output().unwrap();
    assert!(out.status.success() && !contains_plaintext(&out), "{out:?}");
    assert_eq!(f.read("calls"), "age version\nage version\nage encrypt\n");
    assert!(f.read("outside/last.toml").contains("age:Y2lwaGVydGV4dA=="));
    assert_eq!(fs::read_dir(f.0.join("state/overlay")).unwrap().count(), 0);
}

#[test]
fn f09_seal_missing_recipients_stop_before_decrypt_prompt_or_first_write() {
    for (policy, source) in [
        ("backend='age'\n", old_source()),
        ("backend='gpg'\n", "[secret]\nTOKEN=false\n".into()),
    ] {
        let f = seal_fixture(policy, &source);
        f.write("outside/first.toml", PLAIN_SOURCE);
        let out = ordinary_seal(&f).output().unwrap();
        assert!(!f.0.join("calls").exists(), "{}", f.read("calls"));
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("recipients are required"),
            "{out:?}"
        );
        assert!(!contains_plaintext(&out));
        assert_eq!(f.read("outside/first.toml"), PLAIN_SOURCE);
        assert_eq!(f.read("outside/last.toml"), source);
    }
}

#[test]
fn f09_seal_empty_age_output_keeps_pending_plaintext() {
    let source = "[secret]\nTOKEN='NEW_CANARY'\n";
    let f = seal_fixture(SEAL_AGE, source);
    f.write("empty-age-encrypt", "");
    let out = ordinary_seal(&f).output().unwrap();
    assert_eq!(f.read("calls"), "age version\nage version\nage encrypt\n");
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("no ciphertext"));
    assert!(!contains_plaintext(&out));
    assert_eq!(f.read("outside/last.toml"), source);
}

#[test]
fn f09_seal_rejects_malformed_hybrid_before_any_probe_or_replacement() {
    for (policy, data, first) in [
        (SEAL_HYBRID, "hybrid:bad", PLAIN_SOURCE.to_owned()),
        (SEAL_AGE, "hybrid:AA==", old_source()),
        ("gpg_recipients=['test']\n", "hybrid:", old_source()),
    ] {
        let last = format!("[secret]\nTOKEN=true\nNEW='NEW_CANARY'\n[payload]\ndata='{data}'\n");
        let f = seal_fixture(policy, &last);
        f.write("outside/first.toml", &first);
        // The bare "hybrid:" input also occurs in backtrace symbols like hybrid::validate.
        let out = ordinary_seal(&f)
            .env("RUST_BACKTRACE", "0")
            .env("RUST_LIB_BACKTRACE", "0")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains("last.toml"),
            "{out:?}"
        );
        assert!(
            stderr.contains("invalid hybrid Base64")
                || stderr.contains("truncated hybrid envelope"),
            "{out:?}"
        );
        assert!(
            !contains_plaintext(&out) && !stderr.contains(data),
            "{out:?}"
        );
        assert_eq!(f.read("outside/last.toml"), last);
        assert_eq!(f.read("outside/first.toml"), first);
        assert!(!f.0.join("calls").exists(), "{}", f.read("calls"));
        assert!(out.stdout.is_empty(), "{out:?}");
    }
}

#[test]
fn f09_seal_hybrid_rejects_empty_probes_and_wrappers_at_the_failing_tool() {
    let source = old_source();
    let calls = "gpg version\nage version\ngpg keys\ngpg probe\nage version\nage probe\ngpg decrypt\ngpg wrap\nage version\nage wrap\n";
    for failure in ["", "gpg probe", "age probe", "gpg wrap", "age wrap"] {
        let f = seal_fixture(SEAL_HYBRID, &source);
        if !failure.is_empty() {
            f.write(&format!("empty-{}", failure.replace(' ', "-")), "");
        }
        let out = ordinary_seal(&f).output().unwrap();
        assert!(!contains_plaintext(&out), "{out:?}");
        if failure.is_empty() {
            assert!(out.status.success(), "{out:?}");
            assert_eq!(f.read("calls"), calls);
            assert!(f.read("outside/last.toml").contains("hybrid:"));
            // Re-seal the valid envelope through the synthetic GPG wrapper.
            f.write(
                "state/config.toml",
                "schema_version=3\nhybrid_decrypt_backend='gpg'\n",
            );
            f.write("calls", "");
            let resealed = ordinary_seal(&f).output().unwrap();
            assert!(
                resealed.status.success() && !contains_plaintext(&resealed),
                "{resealed:?}"
            );
            assert_eq!(f.read("calls"), calls);
        } else {
            let end = calls.find(failure).unwrap() + failure.len() + 1;
            assert_eq!(f.read("calls"), &calls[..end], "{failure}: {out:?}");
            assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("no ciphertext"));
            assert_eq!(f.read("outside/last.toml"), source);
        }
    }
}

#[test]
fn workspace_seal_rejects_nonregular_layers_before_rewriting_valid_sources() {
    let f = Fixture::new();
    f.write(
        "outside/shine.workspace.toml",
        "[env]\nfiles=['base.toml','missing.toml','local.toml']\n",
    );
    let base = "[plain]\nLABEL='sample'\n";
    f.write("outside/base.toml", base);
    fs::create_dir(f.0.join("outside/local.toml")).unwrap();
    f.fail(false, &["secret", "seal"], "regular");
    assert_eq!(f.read("outside/base.toml"), base);
    fs::remove_dir(f.0.join("outside/local.toml")).unwrap();
    let output = f.ok(false, &["secret", "seal"]);
    assert_eq!(output.lines().count(), 1, "{output}");
    assert!(f.read("outside/base.toml").contains("[payload]"));
}

#[test]
fn workspace_seal_processes_aliases_of_one_source_once() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("outside/layers")).unwrap();
    f.write(
        "outside/shine.workspace.toml",
        "[env]\nfiles=['base.toml','layers/../base.toml']\n",
    );
    f.write("outside/base.toml", "[plain]\nLABEL='sample'\n");
    let output = f.ok(false, &["secret", "seal"]);
    assert_eq!(
        output
            .lines()
            .filter(|line| line.starts_with("sealed "))
            .count(),
        1,
        "{output}"
    );
    let source: toml::Value = toml::from_str(&f.read("outside/base.toml")).unwrap();
    assert_eq!(source["plain"]["LABEL"].as_str(), Some("sample"));
    assert_eq!(source["payload"]["data"].as_str(), Some(""));
}

const PLAIN_SOURCE: &str = "[plain]\nLABEL='sample'\n";

#[test]
fn workspace_seal_shares_one_lock_across_sources_and_calling_directories() {
    let f = Fixture::new();
    f.write(
        "project/shine.workspace.toml",
        "[env]\nfiles=['.env','child/.env.dev']\n",
    );
    f.write("project/.env", PLAIN_SOURCE);
    f.write("project/child/.env.dev", PLAIN_SOURCE);
    let single = [
        "secret",
        "seal",
        "--workspace",
        "../project/shine.workspace.toml",
        "../project/child/.env.dev",
    ];
    let lock_path = f.0.join("project/.shine-seal.lock");
    let lock = fs::File::create_new(&lock_path).unwrap();
    lock.try_lock().unwrap();
    f.fail(true, &["secret", "seal"], "another Shine seal is active");
    f.fail(false, &single, "another Shine seal is active");
    assert_eq!(f.read("project/.env"), PLAIN_SOURCE);
    assert_eq!(f.read("project/child/.env.dev"), PLAIN_SOURCE);
    drop(lock);

    f.ok(false, &single);
    assert!(f.read("project/child/.env.dev").contains("[payload]"));
    assert_eq!(f.read("project/.env"), PLAIN_SOURCE);
    let batch = f
        .command(true)
        .current_dir(f.0.join("project"))
        .args(["env", "secret", "seal"])
        .output()
        .unwrap();
    assert!(batch.status.success(), "{batch:?}");
    f.ok(true, &["secret", "seal", ".env.dev"]);
    assert!(f.read("project/.env").contains("[payload]"));
    assert!(lock_path.is_file());
    assert_eq!(fs::read_dir(f.0.join("project")).unwrap().count(), 4);
    assert_eq!(fs::read_dir(f.0.join("project/child")).unwrap().count(), 1);
    assert_eq!(fs::read_dir(f.0.join("outside")).unwrap().count(), 0);
}

#[test]
fn standalone_seal_uses_one_lock_beside_the_sources() {
    let f = Fixture::new();
    f.fail(
        false,
        &["secret", "seal", "../project/.shine-seal.lock"],
        "resolving seal lock scope",
    );
    assert!(!f.0.join("project/.shine-seal.lock").exists());
    for name in [".env", ".env.dev"] {
        f.write(&format!("project/{name}"), PLAIN_SOURCE);
        f.ok(false, &["secret", "seal", &format!("../project/{name}")]);
        assert!(f.read(&format!("project/{name}")).contains("[payload]"));
    }
    assert!(f.0.join("project/.shine-seal.lock").is_file());
    assert_eq!(fs::read_dir(f.0.join("project")).unwrap().count(), 4);
    assert_eq!(fs::read_dir(f.0.join("outside")).unwrap().count(), 0);
}

#[test]
fn workspace_seal_succeeds_with_legacy_locks_retained_or_cleaned_before_upgrade() {
    let legacy = [
        ".env.shine-seal.lock",
        ".env.dev.shine-seal.lock",
        "shine.workspace.toml.shine-seal.lock",
    ];
    for keep_legacy in [true, false] {
        let f = Fixture::new();
        f.write(
            "project/shine.workspace.toml",
            "[env]\nfiles=['.env','.env.dev']\n",
        );
        for name in [".env", ".env.dev"] {
            f.write(&format!("project/{name}"), PLAIN_SOURCE);
        }
        for name in legacy {
            let path = f.0.join("project").join(name);
            fs::write(&path, "legacy").unwrap();
            if !keep_legacy {
                fs::remove_file(path).unwrap();
            }
        }
        f.ok(true, &["secret", "seal"]);
        assert!(f.0.join("project/.shine-seal.lock").is_file());
        for name in legacy {
            let path = f.0.join("project").join(name);
            if keep_legacy {
                assert_eq!(fs::read_to_string(path).unwrap(), "legacy");
            } else {
                assert!(!path.exists());
            }
        }
    }
}

#[test]
fn f16_seal_rejects_another_workspaces_active_lock_before_any_write() {
    let f = Fixture::new();
    f.write(
        "project/shine.workspace.toml",
        "[env]\nfiles=['.env','child/.shine-seal.lock']\n",
    );
    f.write("project/.env", PLAIN_SOURCE);
    let path = f.0.join("project/child/.shine-seal.lock");
    let held = fs::File::create_new(&path).unwrap();
    held.try_lock().unwrap();
    for args in [
        &["secret", "seal", ".shine-seal.lock"][..],
        &["secret", "seal"],
    ] {
        f.fail(true, args, "active seal lock");
        assert_eq!(f.read("project/.env"), PLAIN_SOURCE);
        let probe = fs::File::options().write(true).open(&path).unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
    }
    drop(held);
    assert_eq!(fs::read(&path).unwrap(), b"");
    f.write("project/child/.shine-seal.lock", PLAIN_SOURCE);
    f.ok(true, &["secret", "seal"]);
    assert!(
        f.read("project/child/.shine-seal.lock")
            .contains("[payload]")
    );
}

#[test]
fn f16_seal_pins_a_same_named_source_and_rejects_an_identical_replacement() {
    use std::process::Stdio;
    let f = Fixture::new();
    fake_encryption_tools(&f);
    f.write(
        "project/shine.workspace.toml",
        "[env]\nfiles=['child/.shine-seal.lock']\n[env.encryption]\ngpg_recipients=['fixture']\n",
    );
    let path = f.0.join("project/child/.shine-seal.lock");
    let moved = path.with_file_name("held");
    let original = "[secret]\nTOKEN='PENDING_CANARY'\n";
    fs::write(&path, original).unwrap();
    let ready = f.0.join("ready");
    let release = f.0.join("release");
    let seal = || {
        let mut cmd = f.command(true);
        cmd.env("PATH", f.0.join("tools"))
            .env("SIGNAL", &ready)
            .env("RELEASE", &release)
            .args(["env", "secret", "seal"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };
    let child = seal().spawn().unwrap();
    wait_for(&ready);
    let probe = fs::File::options().write(true).open(&path).unwrap();
    assert!(matches!(
        probe.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(probe);
    fs::rename(&path, &moved).unwrap();
    fs::write(&path, original).unwrap();
    fs::write(&release, "").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("seal source lock changed"),
        "{out:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let retry = seal().output().unwrap();
    assert!(retry.status.success(), "{retry:?}");
    let sealed = fs::read_to_string(path).unwrap();
    assert!(sealed.contains("[payload]") && !sealed.contains("PENDING_CANARY"));
    assert_eq!(fs::read_to_string(moved).unwrap(), original);
}

#[test]
fn seal_rejects_its_own_lock_before_any_replacement() {
    let f = Fixture::new();
    f.write(
        "project/shine.workspace.toml",
        "[env]\nfiles=['.env','child/../.shine-seal.lock']\n",
    );
    for path in [
        "project/.env",
        "project/.shine-seal.lock",
        "project/child/.shine-seal.lock",
    ] {
        f.write(path, PLAIN_SOURCE);
    }
    for (project, args) in [
        (true, &["secret", "seal"][..]),
        (true, &["secret", "seal", "../.shine-seal.lock"][..]),
        (
            false,
            &["secret", "seal", "../project/.shine-seal.lock"][..],
        ),
    ] {
        f.fail(project, args, "rename the source before sealing");
        assert_eq!(f.read("project/.env"), PLAIN_SOURCE);
        assert_eq!(f.read("project/.shine-seal.lock"), PLAIN_SOURCE);
    }
    f.ok(true, &["secret", "seal", ".shine-seal.lock"]);
    assert!(
        f.read("project/child/.shine-seal.lock")
            .contains("[payload]")
    );
}

#[test]
fn ordinary_workspace_runs_overlap_while_the_seal_lock_is_held() {
    use std::process::Stdio;
    let f = Fixture::new();
    f.write(
        "project/shine.workspace.toml",
        "[env]\ndefault_mode='dev'\nfiles=['.env']\n",
    );
    f.write("project/.env", PLAIN_SOURCE);
    let lock = fs::File::create_new(f.0.join("project/.shine-seal.lock")).unwrap();
    lock.try_lock().unwrap();

    // Both commands signal readiness, then wait for EOF on their own stdin.
    let children = ["first", "second"].map(|name| {
        let mut cmd = f.command(true);
        cmd.args(["env", "run", "--"]);
        #[cfg(unix)]
        cmd.args(["sh", "-c", r#": > "$SIGNAL"; read -r gate; exit 0"#]);
        #[cfg(windows)]
        cmd.args([
            "cmd",
            "/d",
            "/c",
            r#"echo ready>%SIGNAL% & set /p gate= & exit /b 0"#,
        ]);
        cmd.env("SIGNAL", name)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap()
    });
    for name in ["first", "second"] {
        wait_for(&f.0.join("project/child").join(name));
    }
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn workspace_seal_rejects_invalid_declared_and_default_modes_before_expansion() {
    let f = Fixture::new();
    let source = "[plain]\nLABEL='sample'\n";
    for name in ["dev", "QA West"] {
        f.write(&format!("outside/{name}.toml"), source);
    }
    for modes in [
        "modes=['dev','QA West']\ndefault_mode='dev'",
        "modes=['dev']\ndefault_mode='QA West'",
    ] {
        f.write(
            "outside/shine.workspace.toml",
            &format!("[env]\nfiles=['{{mode}}.toml']\n{modes}\n"),
        );
        f.fail(false, &["secret", "seal"], "mode must contain only");
        for name in ["dev", "QA West"] {
            assert_eq!(f.read(&format!("outside/{name}.toml")), source);
        }
    }
}

#[test]
fn workspace_readers_omit_invalid_document_contents_before_execution_or_export() {
    let mut leaks = Vec::new();
    for (file, invalid) in [
        (
            "shine.workspace.toml",
            "version='WORKSPACE_DOCUMENT_CANARY'\n[env]\nfiles=['values.toml']\n",
        ),
        (
            "shine.workspace.toml",
            "version=2\n[env]\nfiles=['values.toml']\nunknown='WORKSPACE_DOCUMENT_CANARY' invalid\n",
        ),
        (
            "shine.config.local.toml",
            "hybrid_decrypt_backend=['WORKSPACE_DOCUMENT_CANARY']\n",
        ),
        (
            "shine.config.local.toml",
            "hybrid_decrypt_backend='WORKSPACE_DOCUMENT_CANARY' invalid\n",
        ),
    ] {
        let f = Fixture::new();
        f.write("state/config.toml", "schema_version=3\n");
        f.write(
            "outside/shine.workspace.toml",
            "version=2\n[env]\nfiles=['values.toml']\n",
        );
        f.write(
            "outside/values.toml",
            "version=1\n[plain]\nPUBLIC='visible'\n",
        );
        f.write(&format!("outside/{file}"), invalid);
        let originals: Vec<_> = [
            "state/config.toml",
            "outside/shine.workspace.toml",
            "outside/values.toml",
            &format!("outside/{file}"),
        ]
        .into_iter()
        .map(|p| (p.to_owned(), f.read(p)))
        .collect();
        for args in [
            vec![
                "env",
                "run",
                "--mode",
                "test",
                "--",
                "shine-never-start-this-command",
            ],
            vec![
                "env",
                "workspace",
                "export",
                "--mode",
                "test",
                "--format",
                "dotenv",
                "--output",
                "out.env",
            ],
        ] {
            let out = f.command(false).args(args).output().unwrap();
            assert_eq!(out.status.code(), Some(1), "{file}: {out:?}");
            assert!(out.stdout.is_empty(), "{file}: {out:?}");
            let stderr = String::from_utf8(out.stderr).unwrap();
            if stderr.contains("WORKSPACE_DOCUMENT_CANARY") {
                leaks.push(format!("{file}: {stderr}"));
            }
            assert!(
                stderr.contains("parsing ") && stderr.contains(file),
                "{file}: {stderr}"
            );
            for (path, bytes) in &originals {
                assert_eq!(&f.read(path), bytes, "{path}");
            }
            assert!(!f.0.join("outside/out.env").exists());
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

#[cfg(unix)]
#[test]
fn workspace_cache_warnings_preserve_fallback_binary_streams_and_exit_status() {
    use std::process::Stdio;
    for case in ["malformed", "directory", "write", "mirror"] {
        let f = output_path_fixture();
        f.write("state/config.toml", "schema_version=3\n");
        let mut workspace =
            "version=2\n[env]\nfiles=['values.toml']\noverride_process_env=true\n".to_owned();
        if matches!(case, "write" | "mirror") {
            workspace.push_str("[env.encryption]\nbackend='gpg'\ngpg_recipients=['test']\n");
            fake_gpg(&f);
        }
        f.write("outside/shine.workspace.toml", &workspace);
        let source = "version=1\n[plain]\nPUBLIC='visible'\n";
        f.write("outside/values.toml", source);
        let root = fs::canonicalize(f.0.join("outside")).unwrap();
        let id = shine_core::digest::sha256_hex(root.as_os_str().as_encoded_bytes());
        let cache_base = if cfg!(target_os = "macos") {
            f.0.join("home/Library/Caches")
        } else {
            f.0.join("cache")
        };
        let cache = cache_base
            .join("shine/projects")
            .join(id)
            .join("env-test.toml");
        if case == "mirror" {
            fs::create_dir_all(&cache_base).unwrap();
            fs::create_dir_all(f.0.join("state/overlay")).unwrap();
            std::os::unix::fs::symlink(f.0.join("state/overlay"), cache_base.join("shine"))
                .unwrap();
        } else if case != "write" {
            fs::create_dir_all(cache.parent().unwrap()).unwrap();
            if case == "directory" {
                fs::create_dir(&cache).unwrap();
            } else {
                fs::write(&cache, "version='CACHE_WARNING_CANARY'\n").unwrap();
            }
        }
        let signal = f.0.join("signal");
        let release = f.0.join("release");
        if case == "mirror" {
            fs::write(&release, "go").unwrap();
        }
        let mut paths = vec![f.0.join("tools")];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let child = f
            .command(false)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("XDG_CACHE_HOME", f.0.join("cache"))
            .env("SIGNAL", &signal)
            .env("RELEASE", &release)
            .env("PUBLIC", "inherited")
            .args([
                "env",
                "run",
                "--mode",
                "test",
                "--",
                "/bin/sh",
                "-c",
                "printf '%s' \"$PUBLIC\"; printf '\\000\\377\\n\\r\\200'; exit 23",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if case == "write" {
            wait_for(&signal);
            fs::create_dir_all(cache.parent().unwrap().parent().unwrap()).unwrap();
            fs::write(cache.parent().unwrap(), b"preserved blocker").unwrap();
            fs::write(&release, b"go").unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(23), "{case}: {out:?}");
        assert_eq!(out.stdout, b"visible\x00\xff\n\r\x80", "{case}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1, "{case}: {stderr:?}");
        assert!(
            stderr.starts_with(if matches!(case, "write" | "mirror") {
                "Warning: could not update environment cache:"
            } else {
                "Warning: ignoring unreadable environment cache:"
            }),
            "{case}: {stderr:?}"
        );
        assert!(
            !stderr.contains(['\r', '\t', '\u{1b}']),
            "{case}: {stderr:?}"
        );
        assert!(!stderr.contains("CACHE_WARNING_CANARY"), "{stderr}");
        assert_eq!(f.read("outside/shine.workspace.toml"), workspace);
        assert_eq!(f.read("outside/values.toml"), source);
        assert_eq!(f.read("state/config.toml"), "schema_version=3\n");
        if case == "write" {
            assert_eq!(
                fs::read(cache.parent().unwrap()).unwrap(),
                b"preserved blocker"
            );
        } else if case == "mirror" {
            assert!(stderr.contains("read-only"));
            assert!(!signal.exists());
            assert_eq!(fs::read_dir(f.0.join("state/overlay")).unwrap().count(), 0);
        } else if case == "directory" {
            assert!(cache.is_dir());
        } else {
            assert_eq!(
                fs::read_to_string(&cache).unwrap(),
                "version='CACHE_WARNING_CANARY'\n"
            );
        }
    }
}

#[test]
fn proxy_install_encodes_receipt_without_changing_target_or_rule() {
    let f = output_path_fixture();
    f.write(
        "state/config.toml",
        "schema_version=3\n# keep comment\n[env]\nOTHER='preserved'\n",
    );
    let name = format!("probe{}", std::env::consts::EXE_SUFFIX);
    let target = f.0.join("tools").join(&name);
    fs::copy(std::env::current_exe().unwrap(), &target).unwrap();
    // Installation observes this executable but must never launch it.
    let out = f
        .command(false)
        .env("PATH", f.0.join("tools"))
        .args(["env", "proxy", "install", "probe", "--with", "TOKEN"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("automatically pass the mapped values"));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
    assert!(
        text.starts_with("installed transparent proxy probe -> "),
        "{text}"
    );
    let config = f.read("state/config.toml");
    assert!(config.contains("# keep comment"));
    let config: toml::Value = toml::from_str(&config).unwrap();
    assert_eq!(config["env"]["OTHER"].as_str(), Some("preserved"));
    assert_eq!(config["env_proxy"][0]["command"].as_str(), Some("probe"));
    assert_eq!(
        config["env_proxy"][0]["mappings"][0].as_str(),
        Some("TOKEN")
    );
    let manifest: toml::Value = toml::from_str(&f.read("state/proxy-manifest.toml")).unwrap();
    assert_eq!(
        Path::new(manifest["entries"]["probe"]["target"].as_str().unwrap()),
        target
    );
}

#[test]
fn f17_proxy_rebind_retains_the_source_until_explicitly_changed() {
    let f = Fixture::new();
    let tools = f.0.join("tools");
    let target = tools.join(format!("demo{}", std::env::consts::EXE_SUFFIX));
    fs::copy(std::env::current_exe().unwrap(), &target).unwrap();
    let install = |source: Option<&str>| {
        let mut cmd = f.command(false);
        cmd.env("PATH", &tools)
            .args([
                "env",
                "proxy",
                "install",
                "demo",
                "--with",
                "TOKEN",
                "--expect-target",
            ])
            .arg(&target);
        if let Some(source) = source {
            cmd.args(["--source", source]);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let config: toml::Table = toml::from_str(&f.read("state/config.toml")).unwrap();
        config["env_proxy"][0].clone()
    };
    let first = install(None);
    assert_eq!(first["source"].as_str(), Some("inherit"));
    f.ok(false, &["proxy", "disable", "demo"]);
    let wrapper = f.0.join("state/bin/demo");
    let original = same_file::Handle::from_path(&wrapper).unwrap();
    let mut grants =
        std::collections::BTreeSet::from([first["grant_id"].as_str().unwrap().to_owned()]);
    for (option, expected) in [
        (Some("project"), "project"),
        (None, "project"),
        (Some("inherit"), "inherit"),
    ] {
        let rule = install(option);
        assert_eq!(rule["source"].as_str(), Some(expected));
        assert_eq!(rule["enabled"].as_bool(), Some(false));
        assert!(grants.insert(rule["grant_id"].as_str().unwrap().to_owned()));
        assert_eq!(same_file::Handle::from_path(&wrapper).unwrap(), original);
        assert!(
            f.ok(false, &["proxy", "list"])
                .contains("demo: TOKEN (disabled by user)")
        );
    }
}

#[test]
fn explain_encodes_local_fields_without_decrypting_or_changing_sources() {
    let f = output_path_fixture();
    f.layers();
    let key = "missing\nFORGED=key\r\t\u{1b}\\literal中文";
    let mut table: toml::Table = toml::from_str(&f.read("state/config.toml")).unwrap();
    let values = table["env"].as_table_mut().unwrap();
    values.insert(key.into(), toml::Value::String("plain".into()));
    values.insert(
        format!("{key}_SECRET"),
        toml::Value::String("gpg:PRIVATE_EXPLAIN_CANARY".into()),
    );
    let config = toml::to_string(&table).unwrap();
    f.write("state/config.toml", &config);
    for selected in ["HTTP_PROXY_PORT", key] {
        for reveal in [false, true] {
            let mut args = vec!["explain", selected];
            if reveal {
                args.push("--reveal");
            }
            let text = f.quiet_stdout(true, &args);
            assert!(!text.contains("PRIVATE_EXPLAIN_CANARY"), "{text:?}");
            assert_eq!(text.contains("    value:"), reveal, "{text:?}");
            if selected == key {
                assert!(
                    text.starts_with("Key: missing\\nFORGED=key\\r\\t\\u{1b}\\literal中文\n"),
                    "{text:?}"
                );
                assert!(!text.contains("run `shine env explain missing"), "{text:?}");
                assert!(text.contains("original key"), "{text:?}");
            }
            assert_display_path(&text);
        }
    }
    assert_eq!(f.read("state/config.toml"), config);
    assert!(!f.0.join("state/update-check.json").exists());
}

#[test]
fn env_write_receipts_encode_paths_preserving_explicit_target_and_inheritance() {
    let f = output_path_fixture();
    f.layers();
    let project = f.read("project/shine.env.toml");
    for args in [
        vec!["set", "HTTP_PROXY_PORT", "new-global", "--global"],
        vec!["delete", "HTTP_PROXY_PORT", "--global"],
    ] {
        let text = f.quiet_stdout(true, &args);
        assert_display_path(&text);
        assert!(text.contains("selected layer remains shadowed"), "{text:?}");
        assert!(text.contains("Current value unchanged."), "{text:?}");
        assert_eq!(f.read("project/shine.env.toml"), project);
        assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "project-env\n");
    }
    assert!(f.read("state/config.toml").contains("# global comment"));
    assert!(!f.0.join("state/update-check.json").exists());
}

#[test]
fn configuration_parse_failures_omit_values_without_writing_any_layer() {
    let paths = [
        "state/config.toml",
        "project/shine.config.toml",
        "overlay/shine.env.toml",
        "state/shine.env.toml",
        "project/shine.env.toml",
    ];
    for path in paths {
        for syntax_error in [true, false] {
            let f = output_path_fixture();
            f.layers();
            let invalid = if syntax_error {
                "TOKEN = \"PRIVATE_CONFIG_CANARY_UNCLOSED\n"
            } else if path.ends_with("config.toml") {
                "gpg_recipients = 'PRIVATE_CONFIG_CANARY_TYPE'\n"
            } else {
                "TOKEN = { value = 'PRIVATE_CONFIG_CANARY_TYPE', description = 7 }\n"
            };
            f.write(path, invalid);
            let before: Vec<_> = paths
                .iter()
                .map(|path| fs::read(f.0.join(path)).unwrap())
                .collect();
            for args in [vec!["get", "TOKEN"], vec!["set", "NEW_TOKEN", "new"]] {
                let result = f.run(true, &args);
                assert_eq!(result.status.code(), Some(1), "{path}: {result:?}");
                assert!(result.stdout.is_empty(), "{result:?}");
                let diagnostic = String::from_utf8(result.stderr).unwrap();
                assert!(diagnostic.contains("TOML parse error"), "{diagnostic}");
                assert!(
                    !diagnostic.contains(['\r', '\t', '\u{1b}'])
                        && !diagnostic.contains("\nFORGED"),
                    "{diagnostic:?}"
                );
                assert!(
                    !diagnostic.contains("PRIVATE_CONFIG_CANARY"),
                    "{diagnostic}"
                );
                assert!(!diagnostic.contains("TOKEN ="), "{diagnostic}");
                for (path, bytes) in paths.iter().zip(&before) {
                    assert_eq!(fs::read(f.0.join(path)).unwrap(), *bytes);
                }
                assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 2);
            }
        }
    }
}

fn legacy_installation(f: &Fixture, name: &str) -> PathBuf {
    let target =
        f.0.join("tools")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/sh", &target).unwrap();
    #[cfg(windows)]
    fs::copy(std::env::var_os("COMSPEC").unwrap(), &target).unwrap();
    write_legacy_proxy(f, name, &target);
    target
}

fn write_legacy_proxy(f: &Fixture, name: &str, target: &Path) {
    // Reconstruct 2.x independently. The current installer never emits --target.
    let state = f.0.join("state");
    let root = state.to_str().unwrap();
    let path = target.to_str().unwrap();
    let bin = state.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let quote = shine_core::shell_quote::posix_single_quote;
    fs::write(bin.join(name), format!("#!/bin/sh\n# shine-env-proxy\nexec shine --config-dir {} env proxy exec --target {} '{}' \"$@\"\n", quote(root), quote(path), name)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        fs::write(bin.join(format!("{name}.cmd")), format!("@echo off\r\nREM shine-env-proxy\r\nshine --config-dir \"{}\" env proxy exec --target \"{}\" {name} %*\r\n",root.replace('%',"%%"),path.replace('%',"%%"))).unwrap();
        fs::write(bin.join(format!("{name}.ps1")),format!("# shine-env-proxy\n& shine --config-dir '{}' env proxy exec --target '{}' {name} @args\nexit $LASTEXITCODE\n",root.replace('\'',"''"),path.replace('\'',"''"))).unwrap();
    }
    let config = fs::read_to_string(state.join("config.toml"))
        .unwrap_or_else(|_| "schema_version=3\n".into());
    f.write(
        "state/config.toml",
        &format!("{config}[[env_proxy]]\ncommand='{name}'\nwith=['VALUE']\n"),
    );
    let receipt = fs::read_to_string(state.join("proxy-manifest.toml"))
        .unwrap_or_else(|_| "[entries]\n".into());
    f.write(
        "state/proxy-manifest.toml",
        &format!(
            "{receipt}{name}={}\n",
            toml::Value::try_from(target).unwrap()
        ),
    );
}

fn rebind_demo(f: &Fixture, target: &Path, mappings: &[&str]) -> String {
    let mut cmd = f.command(false);
    cmd.env("PATH", f.0.join("tools"))
        .args(["env", "proxy", "install", "demo", "--expect-target"])
        .arg(target);
    for mapping in mappings {
        cmd.args(["--with", mapping]);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = f.read("state/config.toml");
    let config: toml::Table = toml::from_str(&text).unwrap();
    let rule = &config["env_proxy"][0];
    assert_eq!(rule["mappings"], toml::Value::try_from(mappings).unwrap());
    assert_eq!(rule["enabled"].as_bool(), Some(false));
    assert!(rule.get("with").is_none());
    text
}

#[test]
fn f17_proxy_rebind_keeps_legacy_mapping_comments() {
    for mapping in ["TOKEN=CHILD", "OTHER=CHILD"] {
        let f = Fixture::new();
        let target = legacy_installation(&f, "demo");
        let neighbor = "[[env_proxy]]\ncommand='other'\nwith=['KEEP'] # neighbor\n";
        f.write("state/config.toml", &format!("schema_version=3\n[[env_proxy]]\ncommand='demo'\n# account for export\nwith=['TOKEN=CHILD'] # mapping\nenabled=false # remain off\n{neighbor}"));
        let text = rebind_demo(&f, &target, &[mapping]);
        assert!(text.contains("# account for export\nmappings="), "{text}");
        assert!(
            text.contains("] # mapping\n") && text.contains("enabled=false # remain off\n"),
            "{text}"
        );
        assert!(text.ends_with(neighbor), "{text}");
    }
}

#[test]
fn f17_proxy_rebind_keeps_notes_with_multiline_mapping_items() {
    for trailing in [",", ""] {
        let f = Fixture::new();
        let target = legacy_installation(&f, "demo");
        let neighbor = "[[env_proxy]]\ncommand='other'\nwith=['KEEP'] # neighbor\n";
        f.write(
            "state/config.toml",
            &format!(
                r#"schema_version=3
[[env_proxy]]
command='demo'
# account
with = [
  "TOKEN=TOKEN", # token note
  # endpoint
  'URL'{trailing}         # URL note
] # paired
enabled=false # remain off
{neighbor}"#
            ),
        );
        // Migrate unchanged, then edit the already-bound array through the CLI.
        for mappings in [
            &["TOKEN=TOKEN", "URL"][..],
            &["TOKEN", "URL"],
            &["TOKEN", "URL", "REGION"],
            &["URL", "REGION", "TOKEN=TOKEN"],
            &["URL", "OTHER", "TOKEN"],
            &["ALT=TOKEN", "URL"],
        ] {
            let text = rebind_demo(&f, &target, mappings);
            assert!(
                text.contains("# account\nmappings = [") && text.contains("] # paired\n"),
                "{text}"
            );
            assert!(
                text.contains("enabled=false # remain off\n") && text.ends_with(neighbor),
                "{text}"
            );
            let comma = |s: &str| {
                if mappings.last() == Some(&s) {
                    trailing
                } else {
                    ","
                }
            };
            assert!(
                text.contains(&format!(
                    "# endpoint\n  'URL'{}         # URL note\n",
                    comma("URL")
                )),
                "{text}"
            );
            assert_eq!(text.matches("# URL note").count(), 1, "{text}");
            if let Some(token) = mappings
                .iter()
                .find(|s| matches!(**s, "TOKEN" | "TOKEN=TOKEN"))
            {
                assert!(
                    text.contains(&format!("\"{token}\"{} # token note\n", comma(token))),
                    "{text}"
                );
            } else {
                assert!(!text.contains("# token note"), "{text}");
            }
        }
    }
}

#[test]
fn f04_proxy_list_includes_project_only_legacy_installations_outside_the_project() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    f.write("state/config.toml", "schema_version=3\n");
    f.write("state/shine.env.toml", "invalid=[");
    f.write("project/shine.env.toml", "invalid=[");
    f.write(
        "project/shine.config.toml",
        "[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\n",
    );
    assert!(f.ok(true, &["proxy", "list"]).contains("demo: blocked"));
    assert!(!proxy_probe_in(&f, &target, "demo", true).status.success());
    assert!(proxy_probe(&f, &target, "demo").status.success());
    let list = f.ok(false, &["proxy", "list"]);
    assert_eq!(list.trim(), "demo: pass-through, no user rule");
    let moved = target.with_extension("moved");
    fs::rename(&target, &moved).unwrap();
    let call = proxy_probe(&f, &target, "demo");
    assert!(!call.status.success() && call.stdout.is_empty(), "{call:?}");
    assert!(
        String::from_utf8_lossy(&call.stderr).contains("no longer exists"),
        "{call:?}"
    );
    let missing = f.ok(false, &["proxy", "list"]);
    assert!(
        missing.contains("demo: blocked") && missing.contains("target"),
        "{missing}"
    );
    fs::rename(&moved, &target).unwrap();
    assert_eq!(f.ok(false, &["proxy", "list"]), list);
    f.write("project/shine.config.toml", "[proxy]\ndisable=['demo']\n");
    assert_eq!(
        f.ok(true, &["proxy", "list"]).trim(),
        "demo: disabled by project"
    );
    fs::remove_file(f.0.join("state/bin/demo")).unwrap();
    assert!(f.ok(false, &["proxy", "list"]).contains("demo: blocked"));
    f.ok(false, &["proxy", "uninstall", "demo"]);
    assert!(f.ok(false, &["proxy", "list"]).contains("No transparent"));
}

#[test]
fn f03_proxy_never_uses_a_hybrid_rule_as_disabled_legacy_pass_through() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let rule = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nenabled=false\nwith=['VALUE']\nmappings=['PRIVATE_CANARY']\ngrant_id='7cd318e3-5b25-411b-a534-8184e580a5ce'\nsource='project'\n";
    f.write("state/config.toml", rule);
    let result = proxy_probe(&f, &target, "demo");
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    assert!(!String::from_utf8_lossy(&result.stderr).contains("PRIVATE_CANARY"));
    assert_eq!(f.read("state/config.toml"), rule);
}

fn proxy_probe(f: &Fixture, target: &Path, name: &str) -> Output {
    proxy_probe_in(f, target, name, false)
}

fn proxy_probe_in(f: &Fixture, target: &Path, name: &str, project: bool) -> Output {
    let mut cmd = f.command(project);
    cmd.args(["env", "proxy", "exec", "--target"])
        .arg(target)
        .arg(name);
    #[cfg(unix)]
    cmd.args(["-c", "echo child"]);
    #[cfg(windows)]
    cmd.args(["/d", "/c", "echo child"]);
    cmd.output().unwrap()
}

fn proxy_lock(f: &Fixture, path: &str) -> fs::File {
    fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(f.0.join(path))
        .unwrap()
}

// Hold the second lock until the child has demonstrably taken the first one.
fn during_proxy_lock_wait(f: &Fixture, cmd: &mut Command, edit: impl FnOnce()) -> Output {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let config = proxy_lock(f, "state/config-write.lock");
    config.try_lock().unwrap();
    let lifecycle = proxy_lock(f, "state/proxy-lifecycle.lock");
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match lifecycle.try_lock() {
            Err(fs::TryLockError::WouldBlock) => break,
            Err(e) => panic!("{e}"),
            Ok(()) => lifecycle.unlock().unwrap(),
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "exited before taking lifecycle lock"
        );
        assert!(
            Instant::now() < deadline,
            "lifecycle lock not held while waiting for config"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    edit();
    drop(config);
    child.wait_with_output().unwrap()
}

#[test]
fn f17_proxy_rechecks_the_reviewed_file_after_waiting_for_the_config_lock() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let files = [
        "state/config.toml",
        "state/proxy-manifest.toml",
        "state/bin/demo",
    ];
    let before = files.map(|p| f.read(p));
    let mut cmd = f.command(false);
    cmd.env("PATH", f.0.join("tools"))
        .args([
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "OTHER",
            "--expect-target",
        ])
        .arg(&target);
    let result = during_proxy_lock_wait(&f, &mut cmd, || {
        fs::rename(&target, f.0.join("original")).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &target).unwrap();
    });
    assert!(
        !result.status.success()
            && String::from_utf8_lossy(&result.stderr).contains("target changed"),
        "{result:?}"
    );
    assert_eq!(files.map(|p| f.read(p)), before);
}

#[test]
fn f03_proxy_exec_does_not_initialize_a_missing_runtime_for_locks() {
    let f = Fixture::new();
    let state = f.0.join("state");
    fs::remove_dir(&state).unwrap();
    let out = proxy_probe(&f, Path::new(env!("CARGO_BIN_EXE_shine")), "demo");
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(!state.exists(), "execution created an uninstalled runtime");
}

#[test]
fn f03_proxy_exec_captures_user_and_receipt_only_after_both_locks() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    f.ok(false, &["proxy", "disable", "demo"]);
    let user = f.read("state/config.toml");
    let manifest = f.read("state/proxy-manifest.toml");
    for path in ["state/config.toml", "state/proxy-manifest.toml"] {
        f.write(path, "incomplete=[");
        let mut cmd = f.command(false);
        cmd.args(["env", "proxy", "exec", "--target"])
            .arg(&target)
            .arg("demo");
        #[cfg(unix)]
        cmd.args(["-c", "echo ready"]);
        #[cfg(windows)]
        cmd.args(["/d", "/c", "echo ready"]);
        let out = during_proxy_lock_wait(&f, &mut cmd, || {
            f.write("state/config.toml", &user);
            f.write("state/proxy-manifest.toml", &manifest);
        });
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ready",
            "{out:?}"
        );
    }
}

#[test]
fn f03_proxy_toggles_recheck_user_after_waiting_for_the_selected_lock() {
    for project in [false, true] {
        let f = Fixture::new();
        legacy_installation(&f, "demo");
        f.write("project/shine.config.toml", "# untouched\n");
        let mut cmd = f.command(project);
        cmd.args(["env", "proxy", "disable", "demo"]);
        if project {
            cmd.arg("--project");
        }
        let replacement = f.read("state/config.toml").replace("VALUE", "OTHER");
        let out =
            during_proxy_lock_wait(&f, &mut cmd, || f.write("state/config.toml", &replacement));
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("changed"),
            "{out:?}"
        );
        assert_eq!(f.read("state/config.toml"), replacement);
        assert_eq!(f.read("project/shine.config.toml"), "# untouched\n");
    }
}

#[test]
fn f03_proxy_rejects_replaced_lifecycle_lock_while_waiting_for_config() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    f.ok(false, &["proxy", "disable", "demo"]);
    let before = f.read("state/config.toml");
    for action in ["exec", "enable"] {
        let mut cmd = f.command(false);
        cmd.args(["env", "proxy", action]);
        if action == "exec" {
            cmd.arg("--target").arg(&target);
        }
        cmd.arg("demo");
        let out = during_proxy_lock_wait(&f, &mut cmd, || {
            let path = f.0.join("state/proxy-lifecycle.lock");
            fs::rename(&path, path.with_extension(action)).unwrap();
            fs::write(path, "").unwrap();
        });
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("lock changed"),
            "{out:?}"
        );
        assert_eq!(f.read("state/config.toml"), before);
    }
}

#[test]
fn f03_proxy_child_wait_does_not_hold_either_lock() {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    f.ok(false, &["proxy", "disable", "demo"]);
    let mut cmd = f.command(false);
    cmd.args(["env", "proxy", "exec", "--target"])
        .arg(&target)
        .arg("demo");
    #[cfg(unix)]
    cmd.args(["-c", r#": > "$SIGNAL"; read -r gate; exit 0"#]);
    #[cfg(windows)]
    {
        // The copied cmd.exe receives ordinary process arguments. Keep CMD
        // quoting and redirection in a script, outside the argv encoder.
        f.write(
            "outside/wait.cmd",
            "@echo off\r\necho ready>\"%SIGNAL%\"\r\nset /p gate=\r\nexit /b 0\r\n",
        );
        cmd.args(["/d", "/c", "wait.cmd"]);
    }
    let signal = f.0.join("ready");
    let mut child = cmd
        .env("SIGNAL", &signal)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(&signal);
    // The target can signal before the parent returns from spawn. Leave stdin
    // open until both locks are available while the proxy is still running.
    let locks = [
        proxy_lock(&f, "state/proxy-lifecycle.lock"),
        proxy_lock(&f, "state/config-write.lock"),
    ];
    let deadline = Instant::now() + Duration::from_secs(5);
    for lock in &locks {
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) => {
                    assert!(Instant::now() < deadline, "lock held during child wait");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("checking proxy lock: {error}"),
            }
        }
    }
    assert!(
        child.try_wait().unwrap().is_none(),
        "proxy exited before stdin closed"
    );
    drop(locks);
    drop(child.stdin.take().unwrap());
    assert!(child.wait().unwrap().success());
}

fn interrupted_receipt(target: &Path) -> String {
    format!(
        "[entries.demo]\nformat='bound-v1'\ntarget={}\nbinding='sha256:{}'\n",
        toml::Value::try_from(target).unwrap(),
        "0".repeat(64)
    )
}

#[test]
fn f03_proxy_interrupted_grant_precedes_user_and_project_sidecars() {
    let f = Fixture::new();
    fake_encryption_tools(&f);
    let tools = f.0.join("tools");
    let target = tools.join(format!("demo{}", std::env::consts::EXE_SUFFIX));
    fs::copy(
        tools.join(format!("gpg{}", std::env::consts::EXE_SUFFIX)),
        &target,
    )
    .unwrap();
    let rule = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\nenabled=true\n[env]\nVALUE_SECRET='age:YQ=='\n";
    let receipt = interrupted_receipt(&target);
    f.write("state/config.toml", rule);
    f.write("state/proxy-manifest.toml", &receipt);
    f.write("project/shine.config.toml", "");
    for path in ["state/shine.env.toml", "project/shine.env.toml"] {
        f.write(path, "PRIVATE_CANARY=[");
        let out = f
            .command(true)
            .env("PATH", &tools)
            .env("SHINE_TEST_ENCRYPT_LOG", "1")
            .args(["env", "proxy", "exec", "--target"])
            .arg(&target)
            .arg("demo")
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        let diagnostic = String::from_utf8_lossy(&out.stderr);
        assert!(
            diagnostic.contains("rebind")
                && !diagnostic.contains("shine.env.toml")
                && !diagnostic.contains("PRIVATE_CANARY"),
            "{out:?}"
        );
        assert!(
            !f.0.join("calls").exists(),
            "unexpected decryption or launch"
        );
        assert_eq!(f.read(path), "PRIVATE_CANARY=[");
        assert_eq!(f.read("state/config.toml"), rule);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
        assert_eq!(f.read("project/shine.config.toml"), "");
        fs::remove_file(f.0.join(path)).unwrap();
    }
}

#[test]
fn f03_proxy_list_omits_invalid_orphan_names_and_keeps_valid_commands() {
    let f = Fixture::new();
    let rule = "schema_version=3\n[[env_proxy]]\ncommand='old'\nwith=['VALUE']\nenabled=false\n";
    let receipt = r#"[entries."demo\nPRIVATE_CANARY\u001b"]
format="bound-v1"
target="/tools/demo"
binding="sha256:invalid"
[entries.orphan]
format="bound-v1"
target="/tools/orphan"
binding="sha256:invalid"
[entries."trailing."]
format="bound-v1"
target="/tools/trailing"
binding="sha256:invalid"
"#;
    f.write("state/config.toml", rule);
    f.write("state/proxy-manifest.toml", receipt);
    let out = f.run(false, &["proxy", "list"]);
    assert!(out.status.success(), "{out:?}");
    for stream in [&out.stdout, &out.stderr] {
        assert!(
            !String::from_utf8_lossy(stream).contains("PRIVATE_CANARY"),
            "{out:?}"
        );
        if cfg!(windows) {
            assert!(
                !String::from_utf8_lossy(stream).contains("trailing."),
                "{out:?}"
            );
        }
    }
    let text = String::from_utf8_lossy(&out.stdout);
    #[cfg(unix)]
    assert!(text.contains("trailing.: blocked"), "{out:?}");
    assert!(
        text.contains("old: VALUE (disabled by user)")
            && text.contains("orphan: blocked")
            && text.contains("invalid proxy command"),
        "{out:?}"
    );
    assert_eq!(f.read("state/config.toml"), rule);
    assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
}

#[test]
fn f03_proxy_project_disable_reports_binding_conflict_or_inspection_warning_after_save() {
    for broken in [false, true] {
        let f = Fixture::new();
        let target = legacy_installation(&f, "demo");
        let user = f.read("state/config.toml");
        let receipt = if broken {
            "PRIVATE_CANARY=[".to_string()
        } else {
            interrupted_receipt(&target)
        };
        f.write("state/proxy-manifest.toml", &receipt);
        f.write("project/shine.config.toml", "");
        let out = f.run(true, &["proxy", "disable", "demo", "--project"]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && !text.contains("Current effective state: disabled"),
            "{out:?}"
        );
        assert!(
            f.read("project/shine.config.toml")
                .contains("enabled = false")
        );
        assert_eq!(f.read("state/config.toml"), user);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
        if broken {
            let warning = String::from_utf8_lossy(&out.stderr);
            assert!(
                warning.contains("proxy rule was saved") && !warning.contains("PRIVATE_CANARY"),
                "{out:?}"
            );
        } else {
            let list = f.ok(true, &["proxy", "list"]);
            assert!(
                list.contains("demo: blocked") && list.contains("rebind"),
                "{list}"
            );
            assert!(
                text.contains(&list.replace("demo: ", "Current effective state: ")),
                "{out:?}"
            );
        }
    }
}

#[test]
fn f03_proxy_toggles_do_not_edit_the_legacy_half_of_an_interrupted_grant() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let receipt = interrupted_receipt(&target);
    f.write("state/proxy-manifest.toml", &receipt);
    for (action, enabled) in [("enable", false), ("disable", true)] {
        let rule = format!(
            "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\nenabled={enabled}\n"
        );
        f.write("state/config.toml", &rule);
        f.fail(false, &["proxy", action, "demo"], "bound proxy");
        assert_eq!(f.read("state/config.toml"), rule);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
    }
}

#[test]
fn f03_proxy_mixed_receipts_verify_binding_without_enabling_a_new_launcher() {
    let f = Fixture::new();
    let old = legacy_installation(&f, "old");
    let target = legacy_installation(&f, "demo");
    let root = f.0.join("state");
    let id = "7cd318e3-5b25-411b-a534-8184e580a5ce";
    let preimage = serde_json::to_vec(&(
        "shine.env-proxy.binding.v1",
        id,
        &root,
        "demo",
        &target,
        "bound-v1",
        [("VALUE", "CHILD")],
        "project",
    ))
    .unwrap();
    let digest = shine_core::digest::sha256_hex(&preimage);
    let receipt = format!(
        "[entries]\nold = {}\n[entries.demo]\nformat='bound-v1'\ntarget={}\nbinding='sha256:{digest}'\n",
        toml::Value::try_from(&old).unwrap(),
        toml::Value::try_from(&target).unwrap()
    );
    let rules = format!(
        "schema_version=3\n[[env_proxy]]\ncommand='old'\nwith=['OLD']\nenabled=false\n[[env_proxy]]\ncommand='demo'\ngrant_id='{id}'\nmappings=['VALUE=CHILD']\nsource='project'\nenabled=false\n"
    );
    f.write("state/config.toml", &rules);
    f.write("state/proxy-manifest.toml", &receipt);
    let list = f.ok(false, &["proxy", "list"]);
    assert!(
        list.contains("demo: blocked (bound proxy launchers")
            && list.contains("old: OLD (disabled by user)"),
        "{list}"
    );
    let out = proxy_probe(&f, &old, "old");
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "child",
        "{out:?}"
    );
    let alias = old
        .parent()
        .unwrap()
        .join(".")
        .join(old.file_name().unwrap());
    assert_ne!(old.as_os_str(), alias.as_os_str());
    let out = proxy_probe(&f, &alias, "old");
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    f.write("state/shine.env.toml", "PRIVATE_CANARY=[");
    for (input, reason) in [
        (rules.clone(), "legacy --target"),
        (
            rules.replace("enabled=false", "enabled=true"),
            "legacy --target",
        ),
        (rules.replace("project", "inherit"), "rebind"),
        (rules.replace("VALUE=CHILD", "VALUE=OTHER"), "rebind"),
        (
            "[[env_proxy]]\ncommand='demo'\nwith=['VALUE=CHILD']\nenabled=false\n".into(),
            "rebind",
        ),
        (
            rules.replace(id, "66ff2f6d-8796-452f-a480-7fbbb4c51cb0"),
            "rebind",
        ),
        (
            rules.split("[[env_proxy]]").next().unwrap().to_owned(),
            "rebind",
        ),
    ] {
        f.write("state/config.toml", &input);
        let out = proxy_probe(&f, &target, "demo");
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
        if reason == "rebind" {
            assert!(f.ok(false, &["proxy", "list"]).contains("demo: blocked"));
        }
        assert_eq!(f.read("state/config.toml"), input);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
    }
    fs::remove_file(root.join("shine.env.toml")).unwrap();
    f.write(
        "project/shine.config.toml",
        "[[env_proxy]]\ncommand='demo'\nwith=[]\nenabled=false\n",
    );
    f.write(
        "state/config.toml",
        &rules.replace("VALUE=CHILD", "VALUE=OTHER"),
    );
    f.fail(
        true,
        &[
            "proxy",
            "exec",
            "--target",
            target.to_str().unwrap(),
            "demo",
        ],
        "rebind",
    );
    f.write("state/config.toml", &rules);
    f.write("project/shine.config.toml", &rules);
    assert!(
        f.ok(true, &["proxy", "list"])
            .contains("demo: blocked (project proxy rules")
    );
    let wrapper = f.read("state/bin/demo");
    for action in ["enable", "disable", "uninstall", "install"] {
        let mut command = f.command(false);
        command
            .env("PATH", f.0.join("tools"))
            .args(["env", "proxy", action, "demo"]);
        if action == "install" {
            command.args(["--with", "OTHER"]);
        }
        let out = command.output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("bound proxy"),
            "{out:?}"
        );
        assert_eq!(f.read("state/config.toml"), rules);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
        assert_eq!(f.read("state/bin/demo"), wrapper);
    }
    f.ok(false, &["proxy", "uninstall", "old"]);
    assert_eq!(f.read("state/bin/demo"), wrapper);
    let surviving: toml::Table = toml::from_str(&f.read("state/proxy-manifest.toml")).unwrap();
    let original: toml::Table = toml::from_str(&receipt).unwrap();
    assert_eq!(surviving["entries"]["demo"], original["entries"]["demo"]);
    assert!(
        f.ok(false, &["proxy", "list"])
            .contains("demo: blocked (bound proxy launchers")
    );
}

#[test]
fn f02_proxy_invalid_receipt_name_is_not_printed_by_self_uninstall() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    // Self removal inspects the retired service before checking proxy receipts.
    // Keep the host's service manager out of both preview and application.
    let manager = match std::env::consts::OS {
        "macos" => "launchctl",
        "windows" => "powershell.exe",
        _ => "systemctl",
    };
    f.write(
        "tools/manager.rs",
        r#"fn main() {
        if cfg!(windows) { println!("absent"); }
        if cfg!(target_os = "linux") { println!("LoadState=not-found\nActiveState=inactive"); }
    }"#,
    );
    let tools = f.0.join("tools");
    let build = Command::new("rustc")
        .current_dir(&tools)
        .args(["manager.rs", "-o", manager])
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let receipt = format!(
        "[entries]\n\"demo\\nFORGED=CANARY\\r\\t\\u001b\" = {}\n",
        toml::Value::try_from(&target).unwrap()
    );
    f.write("state/proxy-manifest.toml", &receipt);
    let config = f.read("state/config.toml");
    let launchers = || {
        ["demo", "demo.cmd", "demo.ps1"].map(|name| {
            (cfg!(windows) || name == "demo").then(|| f.read(&format!("state/bin/{name}")))
        })
    };
    let before = launchers();
    for flag in ["--dry-run", "--yes"] {
        let out = f
            .command(false)
            .env("PATH", &tools)
            .env("XDG_CONFIG_HOME", f.0.join("home/.config"))
            .env_remove("FORCE_COLOR")
            .env_remove("CLICOLOR_FORCE")
            .env("NO_COLOR", "1")
            .args(["self", "uninstall", flag])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("proxy command must be a bare command name"),
            "{out:?}"
        );
        for stream in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(stream).replace("\r\n", "\n");
            assert!(
                !text.contains("FORGED") && !text.contains(['\r', '\t', '\u{1b}']),
                "{text:?}"
            );
        }
        assert_eq!(f.read("state/config.toml"), config);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
        assert_eq!(launchers(), before);
    }
}

#[test]
fn f02_proxy_missing_launchers_require_explicit_repair_or_removal() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "probe");
    f.ok(false, &["proxy", "disable", "probe"]);
    for legacy in [true, false] {
        let receipt = f.read("state/proxy-manifest.toml");
        fs::remove_dir_all(f.0.join("state/bin")).unwrap();
        let mut cmd = f.command(false);
        if legacy {
            cmd.args(["env", "proxy", "exec", "--target"])
                .arg(&target)
                .arg("probe");
        } else {
            cmd.args(["env", "proxy", "__launch", "--", "probe"]);
        }
        let out = cmd.output().unwrap();
        let msg = if legacy {
            "launcher is missing"
        } else {
            "launcher set is incomplete"
        };
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(msg),
            "{out:?}"
        );
        assert!(!f.0.join("state/bin").exists());
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
        if legacy {
            let out = f
                .command(false)
                .env("PATH", f.0.join("tools"))
                .args([
                    "env",
                    "proxy",
                    "install",
                    "probe",
                    "--with",
                    "VALUE",
                    "--expect-target",
                ])
                .arg(&target)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(f.read("state/bin/probe").contains("__launch -- 'probe'"));
            assert!(
                f.ok(false, &["proxy", "list"])
                    .contains("(disabled by user)")
            );
        }
    }
    f.ok(false, &["proxy", "uninstall", "probe"]);
    assert!(!f.read("state/config.toml").contains("env_proxy"));
    assert!(!f.read("state/proxy-manifest.toml").contains("probe"));
}

#[test]
fn f01_proxy_discovery_skips_another_installation_and_shine_aliases() {
    let other = Fixture::new();
    legacy_installation(&other, "probe");
    let f = Fixture::new();
    let alias = f.0.join("tools");
    let program = format!("probe{}", std::env::consts::EXE_SUFFIX);
    // Keep both links on the fixture volume and leave the build artifact alone.
    let binary = f.0.join(format!("shine{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_shine"), &binary).unwrap();
    fs::hard_link(&binary, alias.join(&program)).unwrap();
    #[cfg(windows)]
    f.write("tools/probe", "plain file shadowed by Shine");
    let install = |paths: &[PathBuf]| {
        f.command_from(&binary, false)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .args(["env", "proxy", "install", "probe", "--with", "TOKEN"])
            .output()
            .unwrap()
    };
    let mut paths = vec![other.0.join("state/bin"), alias];
    let rejected = install(&paths);
    assert!(!rejected.status.success(), "{rejected:?}");
    for path in [
        "state/config.toml",
        "state/proxy-manifest.toml",
        "state/bin/probe",
    ] {
        assert!(!f.0.join(path).exists());
    }
    paths.push(other.0.join("tools"));
    let installed = install(&paths);
    assert!(installed.status.success(), "{installed:?}");
    let receipt: toml::Value = toml::from_str(&f.read("state/proxy-manifest.toml")).unwrap();
    assert_eq!(
        Path::new(receipt["entries"]["probe"]["target"].as_str().unwrap()),
        other.0.join("tools").join(program)
    );
}

#[cfg(windows)]
#[test]
fn f01_windows_proxy_binds_the_exe_and_rejects_a_shadowed_target() {
    let f = Fixture::new();
    let tools = f.0.join("tools");
    let plain = tools.join("probe");
    let exe = tools.join("probe.exe");
    let interpreter = std::env::var_os("COMSPEC").unwrap();
    fs::copy(&interpreter, &plain).unwrap();
    let install = |expected: &Path| {
        let output = f
            .command(false)
            .env("PATH", &tools)
            .args([
                "env",
                "proxy",
                "install",
                "probe",
                "--with",
                "VALUE",
                "--expect-target",
            ])
            .arg(expected)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        f.ok(false, &["proxy", "disable", "probe"]);
        let receipt: toml::Value = toml::from_str(&f.read("state/proxy-manifest.toml")).unwrap();
        PathBuf::from(receipt["entries"]["probe"]["target"].as_str().unwrap())
    };
    let run = || {
        f.command(false)
            .args(["env", "proxy", "__launch", "--"])
            .args(["probe", "/d", "/c", "echo reached>ran"])
            .output()
            .unwrap()
    };
    assert_eq!(install(&plain), plain);
    fs::copy(&interpreter, &exe).unwrap();
    let rejected = run();
    assert!(
        !rejected.status.success()
            && String::from_utf8_lossy(&rejected.stderr).contains("reinstall"),
        "{rejected:?}"
    );
    assert!(!f.0.join("outside/ran").exists());
    assert_eq!(install(&exe), exe);
    let launched = run();
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(f.read("outside/ran").trim(), "reached");
}

#[cfg(unix)]
#[test]
fn f01_proxy_pass_through_preserves_dispatch_name_and_rejects_a_new_chain() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let tools = f.0.join("tools");
    symlink(env!("CARGO_BIN_EXE_shine"), tools.join("shine")).unwrap();
    let target = legacy_installation(&f, "probe");
    f.ok(false, &["proxy", "disable", "probe"]);
    let call = || {
        f.command(false)
            .env("PATH", &tools)
            .args(["env", "proxy", "exec", "--target"])
            .arg(&target)
            .args(["probe", "-c", "echo chained"])
            .output()
            .unwrap()
    };
    let other = Fixture::new();
    legacy_installation(&other, "probe");
    other.ok(false, &["proxy", "disable", "probe"]);
    for replacement in [other.0.join("state/bin/probe"), tools.join("shine")] {
        fs::remove_file(&target).unwrap();
        symlink(replacement, &target).unwrap();
        let result = call();
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("proxy target"),
            "{result:?}"
        );
    }
    fs::remove_file(&target).unwrap();
    symlink("dispatcher", &target).unwrap();
    for version in ["one", "two"] {
        f.write(
            "tools/update",
            &format!("#!/bin/sh\nprintf '{version}:%s' \"$0\"\n"),
        );
        fs::set_permissions(tools.join("update"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(tools.join("update"), tools.join("dispatcher")).unwrap();
        let result = call();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            result.stdout,
            format!("{version}:{}", target.display()).as_bytes()
        );
    }
}

#[test]
fn proxy_exec_preserves_normal_status_streams_and_injection_selection() {
    for mode in ["enabled", "disabled", "missing"] {
        let f = Fixture::new();
        let target = legacy_installation(&f, "probe");
        let enabled = mode == "enabled";
        let rule = if mode == "missing" { "other" } else { "probe" };
        f.write("state/config.toml",&format!("schema_version=3\n[[env_proxy]]\ncommand='{rule}'\nenabled={enabled}\nwith=['VALUE=CHILD_VALUE']\n[env]\nVALUE='injected'\n"));
        let before = fs::read(f.0.join("state/config.toml")).unwrap();
        for code in [
            0,
            7,
            #[cfg(windows)]
            -1073741510, // STATUS_CONTROL_C_EXIT remains a native Windows exit code.
        ] {
            #[cfg(unix)]
            let args = vec![
                "-c".to_string(),
                "printf 'out:%s:%s\\n' \"$CHILD_VALUE\" \"$1\"; printf 'err\\n' >&2; exit \"$2\""
                    .into(),
                "probe".into(),
                "literal value".into(),
                code.to_string(),
            ];
            #[cfg(windows)]
            let args = vec![
                "/d".to_string(),
                "/c".into(),
                format!("echo out:%CHILD_VALUE%:literal value&echo err>&2&exit /b {code}"),
            ];
            let result = f
                .command(false)
                .env("CHILD_VALUE", "parent")
                .args(["env", "proxy", "exec", "--target"])
                .arg(&target)
                .arg("probe")
                .args(args)
                .output()
                .unwrap();
            if enabled {
                assert!(
                    !result.status.success()
                        && result.stdout.is_empty()
                        && String::from_utf8_lossy(&result.stderr).contains("authorization"),
                    "{result:?}"
                );
                continue;
            }
            assert_eq!(result.status.code(), Some(code), "{mode}: {result:?}");
            let value = "parent";
            let newline = if cfg!(windows) { "\r\n" } else { "\n" };
            assert_eq!(
                result.stdout,
                format!("out:{value}:literal value{newline}").as_bytes()
            );
            assert_eq!(result.stderr, format!("err{newline}").as_bytes());
            assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
        }
        if enabled {
            continue;
        }
        // A different target is never authorized by a disabled rule.
        f.write("tools/non-executable", "not a program");
        let result = f
            .command(false)
            .args(["env", "proxy", "exec", "--target"])
            .arg(f.0.join("tools/non-executable"))
            .arg("probe")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("installed target"),
            "{result:?}"
        );
        assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
    }
}

#[cfg(unix)]
#[test]
fn installed_proxy_forwards_every_argument_after_the_command() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    f.write(
        "state/config.toml",
        "schema_version=3\n[env]\nTEST='value'\n",
    );
    f.write("tools/probe", "#!/bin/sh\nprintf '%s\\0' \"$@\"\n");
    fs::set_permissions(f.0.join("tools/probe"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink(env!("CARGO_BIN_EXE_shine"), f.0.join("tools/shine")).unwrap();
    let tools = f.0.join("tools");
    let install = f
        .command(false)
        .env("PATH", &tools)
        .args(["env", "proxy", "install", "probe", "--with", "TEST"])
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    f.ok(false, &["proxy", "disable", "probe"]);
    for first in ["--help", "--", "--target", "--config-dir"] {
        let args = [
            std::ffi::OsStr::new(first),
            std::ffi::OsStr::from_bytes(b"\xff"),
            std::ffi::OsStr::new(""),
        ];
        let call = |path: &str| {
            Command::new(f.0.join(path))
                .current_dir(f.0.join("outside"))
                .env("PATH", &tools)
                .env("HOME", f.0.join("home"))
                .env_remove("SHINE_PRESETS")
                .args(args)
                .output()
                .unwrap()
        };
        let direct = call("tools/probe");
        let wrapped = call("state/bin/probe");
        assert_eq!(wrapped.status, direct.status, "{first}: {wrapped:?}");
        assert_eq!(wrapped.stdout, direct.stdout, "{first}");
        assert_eq!(wrapped.stderr, direct.stderr, "{first}");
    }
}

#[test]
fn proxy_pass_through_ignores_unrelated_value_layers() {
    let f = Fixture::new();
    legacy_installation(&f, "demo");
    legacy_installation(&f, "unmatched");
    f.write(
        "state/config.toml",
        "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\n",
    );
    f.write("project/shine.env.toml", "broken=[");
    let run = |name: &str| {
        let mut cmd = f.command(true);
        cmd.args(["env", "proxy", "exec", "--target"]);
        cmd.arg(
            f.0.join("tools")
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .arg(name);
        if cfg!(windows) {
            cmd.args(["/d", "/c", "echo ok"]);
        } else {
            cmd.args(["-c", "echo ok"]);
        }
        cmd.output().unwrap()
    };
    f.write(
        "project/shine.config.toml",
        "[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\nenabled=false\n",
    );
    for name in ["demo", "unmatched"] {
        let output = run(name);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }
    f.write("project/shine.config.toml", "");
    let enabled = run("demo");
    assert!(
        !enabled.status.success()
            && String::from_utf8_lossy(&enabled.stderr).contains("no joint authorization")
            && !String::from_utf8_lossy(&enabled.stderr).contains("shine.env.toml"),
        "{enabled:?}"
    );
    f.write("project/shine.config.toml", "env_proxy='invalid'\n");
    assert!(!run("unmatched").status.success());
}

#[test]
fn f10_proxy_install_rejects_runtime_targets_before_target_discovery() {
    let f = Fixture::new();
    f.write("state/config.toml", "schema_version=3\n");
    for spec in ["SHINE_PRESETS", "TOKEN=SHINE_CONFIG_DIR"] {
        f.fail(
            false,
            &["proxy", "install", "demo", "--with", spec],
            "proxy mappings cannot override",
        );
    }
    assert_eq!(f.read("state/config.toml"), "schema_version=3\n");
    assert!(!f.0.join("state/bin/demo").exists());
}

#[test]
fn f04_proxy_bound_project_toggle_only_edits_the_selected_restriction() {
    let f = Fixture::new();
    f.ok(false, &["proxy", "install", "rustc", "--with", "RUST_LOG"]);
    f.ok(false, &["proxy", "disable", "rustc"]);
    let global = f.read("state/config.toml");
    let receipt = f.read("state/proxy-manifest.toml");
    let path = "project/shine.config.toml";
    f.write("state/shine.env.toml", "broken=[");
    f.write("project/shine.env.toml", "broken=[");
    for original in [
        "proxy = { disable=['other'] } # keep\n",
        "proxy.disable=['other'] # keep\n",
        "[proxy]\ndisable=[\n 'other', # keep\n]\n",
    ] {
        f.write(path, original);
        f.ok(true, &["proxy", "disable", "rustc", "--project"]);
        let saved = f.read(path);
        let parsed: toml::Table = toml::from_str(&saved).unwrap();
        assert_eq!(
            parsed["proxy"]["disable"],
            toml::Value::try_from(["other", "rustc"]).unwrap()
        );
        assert!(
            !parsed.contains_key("env_proxy") && saved.contains("# keep"),
            "{saved}"
        );
        f.ok(true, &["proxy", "disable", "rustc", "--project"]);
        assert_eq!(f.read(path), saved);
        f.write("state/proxy-manifest.toml", "[entries]\n");
        f.fail(true, &["proxy", "enable", "rustc", "--project"], "rebind");
        assert_eq!(f.read(path), saved);
        f.write("state/proxy-manifest.toml", &receipt);
        let output = f.ok(true, &["proxy", "enable", "rustc", "--project"]);
        assert!(
            output.contains("Current effective state: disabled"),
            "{output}"
        );
        let current = f.read(path);
        assert!(
            current.contains("# keep") && !current.contains("rustc"),
            "{current}"
        );
        let parsed: toml::Table = toml::from_str(&current).unwrap();
        assert_eq!(
            parsed["proxy"]["disable"],
            toml::Value::try_from(["other"]).unwrap()
        );
        assert_eq!(f.read("state/config.toml"), global);
        assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
    }
    let old = "[[env_proxy]]\ncommand='rustc'\nwith=[]\nenabled=false\n";
    f.write(path, old);
    f.fail(
        true,
        &["proxy", "enable", "rustc", "--project"],
        "legacy project",
    );
    f.ok(true, &["proxy", "disable", "rustc", "--project"]);
    assert_eq!(f.read(path), old);
}

#[test]
fn f04_proxy_project_disable_only_restricts_and_skips_unrelated_layers() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let global = f.read("state/config.toml");
    let local = "presets_overlay_dir='retired'\n[proxy]\ndisable=['demo','other'] # keep\n";
    f.write("project/shine.config.toml", local);
    f.write("project/shine.env.toml", "PRIVATE_CANARY=[");
    f.write("state/shine.env.toml", "PRIVATE_CANARY=[");
    let list = f.ok(true, &["proxy", "list"]);
    assert!(
        list.contains("demo: VALUE (disabled by project)") && list.contains("other: disabled"),
        "{list}"
    );
    let out = proxy_probe_in(&f, &target, "demo", true);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "child",
        "{out:?}"
    );
    assert!(!proxy_probe(&f, &target, "demo").status.success());
    f.fail(
        true,
        &["proxy", "enable", "demo", "--project"],
        "proxy.disable",
    );
    let existing = f.ok(true, &["proxy", "disable", "demo", "--project"]);
    assert!(existing.contains("2.14.2 ignores"), "{existing}");
    assert_eq!(f.read("project/shine.config.toml"), local);
    assert_eq!(f.read("state/config.toml"), global);
    for action in ["disable", "enable"] {
        let out = f.ok(true, &["proxy", action, "demo"]);
        assert!(out.contains("Current effective state: disabled"), "{out}");
    }
    f.write("state/proxy-manifest.toml", &interrupted_receipt(&target));
    let out = proxy_probe_in(&f, &target, "demo", true);
    assert!(
        !out.status.success()
            && out.stdout.is_empty()
            && String::from_utf8_lossy(&out.stderr).contains("rebind"),
        "{out:?}"
    );
    assert!(f.ok(true, &["proxy", "list"]).contains("demo: blocked"));
    assert_eq!(f.read("project/shine.config.toml"), local);
}

#[test]
fn f04_proxy_new_project_entries_cannot_hide_conflicts_or_grant_access() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let global = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\nenabled=false\n[[env_proxy]]\ncommand='safe'\nwith=['SAFE']\nenabled=false\n";
    f.write("state/config.toml", global);
    for project in [
        "[proxy]\ndisable=['demo','demo']\n",
        "[proxy]\ndisable=['demo']\n[[env_proxy]]\ncommand='demo'\nwith=['OTHER=ALIAS']\n",
        "[proxy]\ndisable=['demo']\n[[env_proxy]]\ncommand='demo'\nwith=[]\nenabled=false\n",
    ] {
        f.write("project/shine.config.toml", project);
        let list = f.ok(true, &["proxy", "list"]);
        assert!(
            list.contains("demo: blocked")
                && list.contains("safe: SAFE (disabled by user)")
                && !list.contains("OTHER=ALIAS"),
            "{list}"
        );
        let out = proxy_probe_in(&f, &target, "demo", true);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        for action in ["enable", "disable"] {
            f.fail(true, &["proxy", action, "demo", "--project"], "ambiguous");
        }
        assert_eq!(f.read("project/shine.config.toml"), project);
    }
    for bad in [
        "disable='PRIVATE_CANARY'",
        "disable=['demo', 1]",
        "disable=['../PRIVATE_CANARY']",
        "enable=['demo']",
        "mappings=['PRIVATE_CANARY']",
    ] {
        let project = format!("[env]\nLOCAL='ok'\n[proxy]\n{bad}\n");
        f.write("project/shine.config.toml", &project);
        let out = proxy_probe_in(&f, &target, "demo", true);
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && msg.contains("proxy")
                && !msg.contains("PRIVATE_CANARY"),
            "{out:?}"
        );
        f.fail(true, &["proxy", "list"], "proxy");
        f.fail(true, &["proxy", "disable", "demo", "--project"], "proxy");
        assert_eq!(f.read("project/shine.config.toml"), project);
        assert_eq!(f.ok(true, &["get", "LOCAL"]).trim(), "ok");
    }
    assert_eq!(f.read("state/config.toml"), global);
}

#[test]
fn f05_proxy_repaired_project_only_edits_the_selected_legacy_entry() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let global = f.read("state/config.toml");
    let local = "env_proxy = [{command='demo',with=['OTHER=ALIAS'],enabled=true}] # keep\n[proxy]\ndisable=['another'] # unrelated\n";
    f.write(
        "project/shine.config.toml",
        &local.replace("'another'", "'another','demo'"),
    );
    f.fail(
        true,
        &["proxy", "disable", "demo", "--project"],
        "ambiguous",
    );
    f.write("project/shine.config.toml", local);
    let out = proxy_probe_in(&f, &target, "demo", true);
    assert!(
        !out.status.success()
            && out.stdout.is_empty()
            && String::from_utf8_lossy(&out.stderr).contains("legacy project"),
        "{out:?}"
    );
    f.ok(true, &["proxy", "disable", "demo", "--project"]);
    let disabled = local.replace("enabled=true", "enabled=false");
    assert_eq!(f.read("project/shine.config.toml"), disabled);
    assert!(proxy_probe_in(&f, &target, "demo", true).status.success());
    assert_eq!(f.read("state/config.toml"), global);
    f.ok(true, &["proxy", "uninstall", "demo"]);
    assert_eq!(f.read("project/shine.config.toml"), disabled);
    let list = f.ok(true, &["proxy", "list"]);
    assert!(
        list.contains("demo: disabled")
            && list.contains("another: disabled")
            && !list.contains("OTHER=ALIAS"),
        "{list}"
    );
}

#[test]
fn f05_proxy_duplicate_management_requires_explicit_repair_and_preserves_disable() {
    let f = Fixture::new();
    let target = legacy_installation(&f, "demo");
    let receipt = f.read("state/proxy-manifest.toml");
    let launcher = f.read("state/bin/demo");
    let install = || {
        f.command(false)
            .env("PATH", f.0.join("tools"))
            .args([
                "env",
                "proxy",
                "install",
                "demo",
                "--with",
                "NEW",
                "--expect-target",
            ])
            .arg(&target)
            .output()
            .unwrap()
    };
    let keep = "[[env_proxy]]\ncommand='demo'\nwith=['VALUE']\nenabled=false # retain\n";
    let other = "[[env_proxy]]\ncommand='demo'\nwith=['OTHER']\n";
    for input in [
        format!("{keep}{other}"),
        format!("{other}{keep}"),
        format!("{keep}{keep}"),
        "env_proxy=[{command='demo',with=['A']},{command='demo',with=['B']}]\n".into(),
    ] {
        f.write("state/config.toml", &input);
        for action in ["install", "uninstall"] {
            let out = if action == "install" {
                install()
            } else {
                f.run(false, &["proxy", "uninstall", "demo"])
            };
            assert!(
                !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ambiguous"),
                "{action}: {out:?}"
            );
            assert_eq!(f.read("state/config.toml"), input);
            assert_eq!(f.read("state/proxy-manifest.toml"), receipt);
            assert_eq!(f.read("state/bin/demo"), launcher);
        }
    }
    f.write("state/config.toml", keep);
    assert!(install().status.success());
    assert!(
        f.read("state/config.toml")
            .contains("enabled=false # retain")
    );
    assert!(
        f.ok(false, &["proxy", "list"])
            .contains("demo: NEW (disabled by user)")
    );
    f.ok(false, &["proxy", "enable", "demo"]);
    assert!(
        f.ok(false, &["proxy", "list"])
            .contains("demo: NEW (enabled, source inherit)")
    );
    f.ok(false, &["proxy", "uninstall", "demo"]);
    assert!(!f.0.join("state/bin/demo").exists());
}

#[test]
fn proxy_ambiguous_rules_stop_only_the_affected_command_before_env_loading() {
    let f = Fixture::new();
    let base = "schema_version=3\n[[env_proxy]]\ncommand='safe'\nwith=['SAFE']\nenabled=false\n";
    let one = "[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\n";
    let off = format!("{one}enabled=false\n");
    let on = format!("{one}enabled=true\n");
    let mut pairs = vec![
        format!("{on}{off}"),
        format!("{off}{on}"),
        format!("{off}{off}"),
    ];
    if cfg!(windows) {
        pairs.push(format!("{on}{}", off.replace("demo", "Demo")));
    }
    f.write("project/shine.env.toml", "PRIVATE_CANARY = [");
    for project in [false, true] {
        for pair in &pairs {
            let (global, local) = if project {
                (format!("{base}{one}"), pair.as_str())
            } else {
                (format!("{base}{pair}"), "")
            };
            f.write("state/config.toml", &global);
            f.write("project/shine.config.toml", local);
            let list = f.ok(true, &["proxy", "list"]);
            assert!(
                list.contains("ambiguous") && list.contains("safe: SAFE (disabled by user)"),
                "{list}"
            );
            for action in ["enable", "disable"] {
                let mut args = vec!["proxy", action, "demo"];
                if project {
                    args.push("--project");
                }
                f.fail(true, &args, "ambiguous");
            }
            f.fail(
                true,
                &["proxy", "exec", "--target", "missing", "demo"],
                "ambiguous",
            );
            f.fail(
                true,
                &["proxy", "exec", "--target", "missing", "safe"],
                "no longer exists",
            );
            assert_eq!(f.read("state/config.toml"), global);
            assert_eq!(f.read("project/shine.config.toml"), local);
        }
    }
}

#[test]
fn proxy_legacy_project_mappings_cannot_grant_or_restore_access() {
    let f = Fixture::new();
    let user = "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['USER_TOKEN']\n";
    f.write("state/config.toml", user);
    let legacy = "[[env_proxy]]\ncommand='demo'\nwith=['OTHER=ALIAS']\n";
    let disabled = format!("{legacy}enabled=false\n");
    f.write("project/shine.config.toml", legacy);
    f.write("project/shine.env.toml", "PRIVATE_CANARY = [");
    f.fail(
        true,
        &["proxy", "exec", "--target", "missing", "demo"],
        "legacy project",
    );
    let list = f.ok(true, &["proxy", "list"]);
    assert!(
        list.contains("blocked") && !list.contains("OTHER=ALIAS"),
        "{list}"
    );
    f.write("state/config.toml", "schema_version=3\n");
    f.fail(
        true,
        &["proxy", "exec", "--target", "missing", "demo"],
        "legacy project",
    );
    f.write("state/config.toml", user);
    f.write("project/shine.config.toml", &disabled);
    f.fail(
        true,
        &["proxy", "enable", "demo", "--project"],
        "legacy project",
    );
    f.fail(
        true,
        &["proxy", "exec", "--target", "missing", "demo"],
        "no longer exists",
    );
    assert_eq!(f.read("project/shine.config.toml"), disabled);
    assert_eq!(f.read("state/config.toml"), user);
}

#[test]
fn disabled_user_proxy_refuses_unverifiable_project_conflicts() {
    let f = Fixture::new();
    f.write("project/shine.config.toml", "PRIVATE_CANARY=[");
    f.write("state/shine.env.toml", "PRIVATE_CANARY=[");
    let exe = env!("CARGO_BIN_EXE_shine");
    let args = ["proxy", "exec", "--target", exe, "demo", "--version"];
    for enabled in [true, false] {
        f.write("state/config.toml",&format!("schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\nenabled={enabled}\n"));
        let out = f.run(true, &args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            error.contains("shine.config.toml") && !error.contains("CANARY"),
            "{error}"
        );
    }
}

#[test]
fn broken_managed_overlay_blocks_automatic_fallback_but_absence_is_allowed() {
    let f = Fixture::new();
    f.write(
        "state/config.toml",
        "schema_version=3\npresets_overlay_git='fixture'\n[env]\nTOKEN='PRIVATE_USER_CANARY'\n",
    );
    let target = legacy_installation(&f, "demo");
    let install = f
        .command(false)
        .env("PATH", f.0.join("tools"))
        .args([
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "TOKEN",
            "--expect-target",
        ])
        .arg(&target)
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    #[cfg(unix)]
    let args = ["proxy", "__launch", "--", "demo", "-c", "echo ok"];
    #[cfg(windows)]
    let args = ["proxy", "__launch", "--", "demo", "/d", "/c", "echo ok"];
    assert_eq!(f.ok(false, &args).trim(), "ok");
    #[cfg(not(unix))]
    f.write("state/overlay", "not a checkout");
    #[cfg(unix)]
    std::os::unix::fs::symlink("missing", f.0.join("state/overlay")).unwrap();
    for cmd in [
        &args[..],
        &["get", "TOKEN"],
        &["set", "TOKEN", "other", "--global"],
    ] {
        let output = f.run(false, cmd);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(
            text.contains("overlay") && !text.contains("PRIVATE_"),
            "{text}"
        );
    }
    f.ok(false, &["proxy", "disable", "demo"]);
    assert_eq!(f.ok(false, &args).trim(), "ok");
}

#[test]
fn proxy_legacy_overlay_blocks_automatic_fallback_without_opening_the_old_source() {
    let f = Fixture::new();
    f.write("state/config.toml", "schema_version=3\npresets_overlay_dir='../overlay'\n[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\n");
    f.write("overlay/shine.env.toml", "TOKEN='PRIVATE_USER_CANARY'\n");
    f.write("project/shine.config.toml", "presets_overlay_dir='old'\n");
    for value in [
        None,
        Some("TOKEN='PRIVATE_COMPANY_CANARY'\n"),
        Some("PRIVATE_INVALID_CANARY=["),
    ] {
        if let Some(value) = value {
            fs::create_dir_all(f.0.join("project/old")).unwrap();
            f.write("project/old/shine.env.toml", value);
        }
        let output = f.run(true, &["proxy", "exec", "--target", "missing", "demo"]);
        assert!(!output.status.success() && output.stdout.is_empty());
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(
            text.contains("legacy project overlay") && !text.contains("PRIVATE_"),
            "{text}"
        );
    }
    f.ok(true, &["proxy", "disable", "demo", "--project"]);
    f.fail(
        true,
        &["proxy", "exec", "--target", "missing", "demo"],
        "no longer exists",
    );
}

#[cfg(unix)]
#[test]
fn proxy_refuses_unbound_rules_before_identity_checks_or_decryption() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    for (tool, script) in [
        (
            "gpg",
            r#"#!/bin/sh
printf g >> "$LOG"
printf PRIVATE_DECRYPTED_CANARY
"#,
        ),
        ("age", "#!/bin/sh\nprintf a >> \"$LOG\"\nexit 2\n"),
        ("target", "#!/bin/sh\nprintf t >> \"$LOG\"\n"),
    ] {
        let path = f.0.join("tools").join(tool);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let run = || {
        f.command(true)
            .env("PATH", f.0.join("tools"))
            .env("LOG", f.0.join("log"))
            .args(["env", "proxy", "exec", "--target"])
            .arg(f.0.join("tools/target"))
            .arg("demo")
            .output()
            .unwrap()
    };
    let rules = "[[env_proxy]]\ncommand='demo'\nwith=['FIRST','SECOND']\n[env]\nFIRST_SECRET='YQ=='\nSECOND_SECRET='age:Yg=='\n";
    for (user, project) in [
        ("", "age_identities=[]\n"),
        ("", "age_identity='project.txt'\n"),
        ("age_identity='legacy.txt'\n", ""),
    ] {
        f.write(
            "state/config.toml",
            &format!("schema_version=3\n{user}{rules}"),
        );
        f.write("project/shine.config.toml", project);
        let out = run();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("authorization"),
            "{out:?}"
        );
        assert!(!f.0.join("log").exists());
    }
    f.write("state/config.toml", "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['FIRST']\n[env]\nFIRST_SECRET='YQ=='\n");
    for project in [
        "[[env_proxy]]\ncommand='demo'\nwith=['FIRST=ALIAS']\n",
        "env_proxy=[{command='demo',with=['FIRST']},{command='demo',with=[]}]",
        "presets_overlay_dir='missing'",
    ] {
        f.write("project/shine.config.toml", project);
        let output = run();
        assert!(!output.status.success(), "{output:?}");
        assert!(!f.0.join("log").exists());
    }
    f.write("project/shine.config.toml", "");
    let output = run();
    assert!(
        !output.status.success() && !f.0.join("log").exists(),
        "{output:?}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("authorization"));
}

#[test]
fn proxy_first_global_rule_uses_current_runtime_schema() {
    let f = Fixture::new();
    let install = ["proxy", "install", "rustc", "--with", "RUST_LOG"];
    f.write("project/shine.config.toml", "");
    f.fail(
        true,
        &[&install[..], &["--project"]].concat(),
        "--source project",
    );
    assert_eq!(f.read("project/shine.config.toml"), "");
    assert!(!f.0.join("state/bin").exists());
    assert!(!f.0.join("state/proxy-manifest.toml").exists());
    assert!(!f.0.join("state/config.toml").exists());
    f.ok(false, &install);
    let config: toml::Table = toml::from_str(&f.read("state/config.toml")).unwrap();
    assert_eq!(
        config
            .get("schema_version")
            .and_then(toml::Value::as_integer),
        Some(i64::from(cli::config::CURRENT_RUNTIME_SCHEMA_VERSION))
    );
    f.write("state/config.toml", "schema_version=1\n");
    let receipt: toml::Table = toml::from_str(&f.read("state/proxy-manifest.toml")).unwrap();
    let target = receipt["entries"]["rustc"]["target"].as_str().unwrap();
    f.ok(
        false,
        &[&install[..], &["--expect-target", target]].concat(),
    );
    assert!(f.read("state/config.toml").contains("schema_version=1"));
}

#[test]
fn proxy_rule_edits_retain_comments_and_unrelated_definitions() {
    let f = Fixture::new();
    for rules in [
        "[[env_proxy]]\ncommand='demo'\nwith=['KEY']\nenabled=false # switch\n[[env_proxy]]\ncommand='other'\nwith=['OTHER'] # unrelated note\n",
        "env_proxy = [\n  { command='demo', with=['KEY'], enabled=false }, # switch\n  { command='other', with=['OTHER'] }, # unrelated note\n]\n",
    ] {
        let original = format!("schema_version=3\n{rules}");
        f.write("state/config.toml", &original);
        f.ok(false, &["proxy", "disable", "demo"]);
        assert_eq!(f.read("state/config.toml"), original);
        f.ok(false, &["proxy", "enable", "demo"]);
        assert_eq!(
            f.read("state/config.toml"),
            original.replace("enabled=false", "enabled=true")
        );
    }
    let base =
        "schema_version=3\nenv_proxy = [\n  { command='keep', with=['KEEP'] }, # keep this note\n";
    f.write(
        "state/config.toml",
        &format!("{base}  {{ command='other', with=['OTHER'] }},\n]\n"),
    );
    f.ok(false, &["proxy", "uninstall", "other"]);
    assert!(f.read("state/config.toml").starts_with(base));
    f.ok(false, &["proxy", "install", "rustc", "--with", "RUST_LOG"]);
    assert!(f.read("state/config.toml").starts_with(base));
}

#[test]
fn proxy_uninstall_removes_only_the_selected_inline_rule_and_its_note() {
    let f = Fixture::new();
    let header = "schema_version=3\nenv_proxy = [\n";
    let keep = "  { command='keep', with=['KEEP'] },\n";
    let demo = "  { command='demo', with=['DEMO'] }, # demo-specific override\n";
    let other = "  # explanation for other\n  { command='other', with=['OTHER'] }, # other note\n";
    let footer = "  # end of rules\n]\n";
    for (before, after) in [("", other), (keep, other), (other, keep), (other, "")] {
        f.write(
            "state/config.toml",
            &format!("{header}{before}{demo}{after}{footer}"),
        );
        f.ok(false, &["proxy", "uninstall", "demo"]);
        assert_eq!(
            f.read("state/config.toml"),
            format!("{header}{before}{after}{footer}")
        );
    }
}

#[cfg(unix)]
#[test]
fn installed_proxy_preserves_signal_status_binary_output_and_runtime_state() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for mode in ["enabled", "disabled", "missing"] {
        let f = Fixture::new();
        f.write(
            "state/config.toml",
            "schema_version = 3\n[env]\nCHILD_SOURCE = 'injected'\n",
        );
        f.write("project/shine.config.toml", "# project-only rule\n");
        f.write("tools/probe", "#!/bin/sh\nprintf '\\000OUT:%s:%s\\n' \"$CHILD_VALUE\" \"$2\"\nprintf '\\000ERR\\n' >&2\ncase \"$1\" in\nterm) kill -TERM \"$$\";;\nkill) kill -KILL \"$$\";;\nexit7) exit 7;;\nesac\n");
        fs::set_permissions(f.0.join("tools/probe"), fs::Permissions::from_mode(0o700)).unwrap();
        symlink(env!("CARGO_BIN_EXE_shine"), f.0.join("tools/shine")).unwrap();
        let path = std::env::join_paths(
            std::iter::once(f.0.join("tools"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut install = f.command(mode == "missing");
        install.env("PATH", &path).args([
            "env",
            "proxy",
            "install",
            "probe",
            "--with",
            "CHILD_SOURCE=CHILD_VALUE",
        ]);
        if mode != "missing" {
            let result = install.output().unwrap();
            assert!(result.status.success(), "{result:?}");
        }
        if mode == "missing" {
            write_legacy_proxy(&f, "probe", &f.0.join("tools/probe"));
            // Recreate a 2.x project-only installation without granting new project authority.
            f.write(
                "state/config.toml",
                "schema_version=3\n[env]\nCHILD_SOURCE='injected'\n",
            );
            f.write(
                "project/shine.config.toml",
                "[[env_proxy]]\ncommand='probe'\nwith=['CHILD_SOURCE=CHILD_VALUE']\n",
            );
        }
        if mode == "disabled" {
            f.ok(false, &["proxy", "disable", "probe"]);
        }
        let launcher = f.0.join("state/bin/probe");
        let paths = [
            f.0.join("state/config.toml"),
            f.0.join("project/shine.config.toml"),
            f.0.join("state/proxy-manifest.toml"),
            launcher.clone(),
        ];
        let before = paths
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect::<Vec<_>>();
        for (operation, code) in [
            ("term", 128 + libc::SIGTERM),
            ("kill", 128 + libc::SIGKILL),
            ("exit7", 7),
            ("ok", 0),
        ] {
            let argument = "literal ' \\\nargument";
            let result = Command::new(&launcher)
                .current_dir(f.0.join("outside"))
                .env("HOME", f.0.join("home"))
                .env_remove("SUDO_USER")
                .env_remove("SHINE_PRESETS")
                .env("PATH", &path)
                .env("CHILD_VALUE", "parent")
                .args([operation, argument])
                .output()
                .unwrap();
            assert_eq!(
                result.status.code(),
                Some(code),
                "{mode}/{operation}: {result:?}"
            );
            let value = if mode == "enabled" {
                "injected"
            } else {
                "parent"
            };
            assert_eq!(
                result.stdout,
                format!("\0OUT:{value}:{argument}\n").as_bytes()
            );
            assert_eq!(result.stderr, b"\0ERR\n");
            for (path, bytes) in paths.iter().zip(&before) {
                assert_eq!(fs::read(path).unwrap(), *bytes);
            }
        }
    }
}

#[test]
fn shell_export_rejects_nul_without_altering_raw_values_or_configuration() {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        for value in [
            "\0private-prefix",
            "private-prefix\0private-suffix",
            "private-suffix\0",
        ] {
            let f = Fixture::new();
            let before = f.write_shell_token(shell, value);
            for alias in ["TOKEN", "API_TOKEN"] {
                let result = f.run(false, &["secret", "export", "TOKEN", "--as", alias]);
                assert_eq!(result.status.code(), Some(1), "{shell}: {result:?}");
                assert!(result.stdout.is_empty(), "{result:?}");
                let error = String::from_utf8(result.stderr).unwrap();
                assert!(error.contains("NUL"), "{error}");
                assert!(!error.contains("private-"), "{error}");
                assert!(!error.contains('\0'), "{error}");
            }
            let raw = f.run(false, &["get", "TOKEN"]);
            assert_eq!(raw.status.code(), Some(0), "{raw:?}");
            assert_eq!(raw.stdout, format!("{value}\n").as_bytes());
            assert!(raw.stderr.is_empty(), "{raw:?}");
            assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
            assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 1);
        }
    }
}

#[test]
fn shell_export_valid_literals_round_trip_through_native_shell() {
    #[cfg(unix)]
    let shell = "bash";
    #[cfg(windows)]
    let shell = "powershell";
    for value in ["", "plain", "a ' quote \" $HOME `tick` \\path\nnext\t中文"] {
        let f = Fixture::new();
        let before = f.write_shell_token(shell, value);
        let code = f.quiet_stdout(false, &["secret", "export", "TOKEN", "--as", "API_TOKEN"]);
        #[cfg(unix)]
        let mut consumer = {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &format!("{code}\nprintf '%s' \"$API_TOKEN\"")]);
            command
        };
        #[cfg(windows)]
        let mut consumer = {
            let mut command = Command::new("powershell.exe");
            command.args(["-NoProfile", "-NonInteractive", "-Command", &format!(
                "{code}\n$bytes = [Text.Encoding]::UTF8.GetBytes([string]$env:API_TOKEN); [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)"
            )]);
            command
        };
        let consumed = consumer
            .current_dir(f.0.join("outside"))
            .env_remove("API_TOKEN")
            .output()
            .unwrap();
        assert_eq!(consumed.status.code(), Some(0), "{consumed:?}");
        assert!(consumed.stderr.is_empty(), "{consumed:?}");
        assert_eq!(consumed.stdout, value.as_bytes());
        assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
    }
}

#[cfg(unix)]
const PRESET_SHELLS: &[&str] = &[
    "/bin/bash",
    #[cfg(target_os = "macos")]
    "/bin/zsh",
];

#[cfg(unix)]
#[test]
fn theme_sync_preset_propagates_cli_status_and_applies_only_successful_exports() {
    let f = Fixture::new();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_shine"), f.0.join("tools/shine")).unwrap();
    let preset =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("presets/shell/utils/shine-theme-sync.sh");
    for &shell in PRESET_SHELLS {
        let helper = |args: &[&str]| {
            Command::new(shell)
                .current_dir(f.0.join("outside"))
                .env("HOME", f.0.join("home"))
                .env("PATH", f.0.join("tools"))
                .env("SHELL", shell)
                .env_remove("BASH_ENV")
                .env_remove("SHINE_SYNC_TERMINAL_THEME")
                .env("SHINE_CONFIG_DIR", f.0.join("state"))
                .env("SHINE_TEST_PRESET", &preset)
                .env("SHINE_TERMINAL_THEME", "caller-theme")
                .env("COLORFGBG", "0;15")
                .env("BAT_THEME", "caller-bat")
                .args([
                    "-c",
                    r#"
shine-theme-sync() { . "$SHINE_TEST_PRESET"; }
shine-theme-sync "$@"
result=$?
printf '%s\n' "$SHINE_TERMINAL_THEME" "$BAT_THEME"
exit "$result"
"#,
                    "test",
                ])
                .args(args)
                .output()
                .unwrap()
        };
        f.write("state/config.toml", "sync_terminal_theme = [\n");
        let direct = f.command(false).args(["theme", "sync"]).output().unwrap();
        let direct_code = direct.status.code().unwrap();
        assert_ne!(direct_code, 0);
        let failed = helper(&[]);
        assert_eq!(
            failed.status.code(),
            Some(direct_code),
            "{shell}: {failed:?}"
        );
        assert_eq!(failed.stdout, b"caller-theme\ncaller-bat\n");

        f.write(
            "state/config.toml",
            "schema_version = 3\nsync_terminal_theme = false\n",
        );
        let disabled = helper(&["--auto"]);
        assert!(disabled.status.success(), "{shell}: {disabled:?}");
        assert_eq!(disabled.stdout, b"caller-theme\ncaller-bat\n");
        let manual = helper(&[]);
        assert!(manual.status.success(), "{shell}: {manual:?}");
        assert_eq!(manual.stdout, b"light\ncaller-bat\n");
    }
}

#[cfg(unix)]
#[test]
fn shell_export_preset_preserves_failures_and_only_evaluates_success() {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("presets/shell/utils/shine-env-export.sh");
    for &shell in PRESET_SHELLS {
        for (mode, expected_code, expected_value) in [
            ("valid", 0, "next\nvalue"),
            ("collision", 0, "next\nvalue"),
            ("nul", 1, "parent"),
            ("missing", 1, "parent"),
            ("parse-error", 2, "parent"),
            ("partial-failure", 7, "parent"),
        ] {
            let f = Fixture::new();
            let value = if mode == "nul" {
                "private\0value"
            } else {
                "next\nvalue"
            };
            f.write(
                "state/config.toml",
                &format!(
                    "schema_version = 3\nshell_type = 'bash'\n[env]\nTOKEN = {}\n",
                    toml::Value::String(value.into())
                ),
            );
            let before = fs::read(f.0.join("state/config.toml")).unwrap();
            // Source the actual needs_source preset inside a function, as the shell
            // launcher does. A failing producer's partial stdout must never be eval'd.
            let result = Command::new(shell)
                .current_dir(f.0.join("outside"))
                .env("HOME", f.0.join("home"))
                .env("SHINE_CONFIG_DIR", f.0.join("state"))
                .env_remove("SHINE_PRESETS")
                .env_remove("SUDO_USER")
                .env("SHINE_TEST_BINARY", env!("CARGO_BIN_EXE_shine"))
                .env("SHINE_TEST_PRESET", &source)
                .env("SHINE_TEST_MODE", mode)
                .env("API_TOKEN", "parent")
                .args([
                    "-c",
                    r#"
shine() {
    if [ "$SHINE_TEST_MODE" = partial-failure ]; then
        printf "export API_TOKEN='must-not-run'\n"
        return 7
    fi
    "$SHINE_TEST_BINARY" "$@"
}
wrapped() { . "$SHINE_TEST_PRESET"; }
case "$SHINE_TEST_MODE" in
    missing) wrapped MISSING_TOKEN --as API_TOKEN;;
    parse-error) wrapped TOKEN --invalid-option;;
    collision) wrapped TOKEN --as _shine_export_code;;
    *) wrapped TOKEN --as API_TOKEN;;
esac
export_status=$?
if [ "$SHINE_TEST_MODE" = collision ]; then
    printf '%s' "$_shine_export_code"
else
    printf '%s' "$API_TOKEN"
fi
exit "$export_status"
"#,
                ])
                .output()
                .unwrap();
            assert_eq!(
                result.status.code(),
                Some(expected_code),
                "{mode}: {result:?}"
            );
            assert_eq!(
                result.stdout,
                expected_value.as_bytes(),
                "{mode}: {result:?}"
            );
            if matches!(mode, "valid" | "collision" | "partial-failure") {
                assert!(result.stderr.is_empty(), "{result:?}");
            } else {
                assert!(!result.stderr.is_empty(), "{result:?}");
                assert!(
                    !String::from_utf8_lossy(&result.stderr).contains("private"),
                    "{result:?}"
                );
            }
            assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
        }
    }
}

#[cfg(windows)]
#[test]
fn shell_export_powershell_preset_round_trips_native_pipeline_values() {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("presets/shell/utils/shine-env-export.ps1");
    // PowerShell 5.1 splits native stdout into lines and decodes it using
    // Console.OutputEncoding. Exercise the shipped source helper at that boundary.
    for code_page in [65001, 936] {
        for value in [
            "",
            "plain ' quote \" $HOME `tick` \\path",
            "\nfirst\n",
            "\rfirst\r",
            "first\r\nsecond\r\n",
            "中文😀e\u{301}",
            "'$(throw 'must-not-run')\r\n中文",
        ] {
            let f = Fixture::new();
            f.write(
                "state/config.toml",
                &format!(
                    "schema_version = 3\nshell_type = 'powershell'\n[env]\nTOKEN = {}\n",
                    toml::Value::String(value.into())
                ),
            );
            let before = fs::read(f.0.join("state/config.toml")).unwrap();
            let result = Command::new("powershell.exe")
                .current_dir(f.0.join("outside"))
                .env("SHINE_TEST_BINARY", env!("CARGO_BIN_EXE_shine"))
                .env("SHINE_TEST_CONFIG", f.0.join("state"))
                .env("SHINE_TEST_PRESET", &source)
                .env("SHINE_TEST_CODE_PAGE", code_page.to_string())
                .env_remove("SHINE_PRESETS")
                .env_remove("SHINE_CONFIG_DIR")
                .env("API_TOKEN", "parent")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::GetEncoding([int]$env:SHINE_TEST_CODE_PAGE)
function shine { & $env:SHINE_TEST_BINARY --config-dir $env:SHINE_TEST_CONFIG @args }
function wrapped { . $env:SHINE_TEST_PRESET @args }
wrapped TOKEN --as API_TOKEN
$status = $LASTEXITCODE
if ([Console]::OutputEncoding.CodePage -ne [int]$env:SHINE_TEST_CODE_PAGE) {
    throw 'export changed the parent encoding'
}
$bytes = [Text.Encoding]::UTF8.GetBytes([string]$env:API_TOKEN)
[Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
exit $status
"#,
                ])
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(0), "{code_page}: {result:?}");
            assert!(result.stderr.is_empty(), "{code_page}: {result:?}");
            assert_eq!(result.stdout, value.as_bytes(), "code page {code_page}");
            assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
            assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 1);
        }
    }
}

#[cfg(unix)]
#[test]
fn shell_export_checks_the_decrypted_winner_without_changing_decrypt_output() {
    use std::os::unix::fs::PermissionsExt;
    for value in [
        b"secret-prefix\0secret-suffix".as_slice(),
        b"safe-decrypted",
    ] {
        let f = Fixture::new();
        f.write("state/config.toml", "schema_version = 3\nshell_type = 'bash'\nsecret_backend = 'age'\n[env]\nTOKEN = \"plaintext-\\u0000-fallback\"\nTOKEN_SECRET = 'eA=='\n");
        let before = fs::read(f.0.join("state/config.toml")).unwrap();
        let payload = f.0.join("payload");
        fs::write(&payload, value).unwrap();
        let log = f.0.join("gpg.log");
        let gpg = f.0.join("tools/gpg");
        // An isolated substitute returns public test bytes; no real keys or tools.
        fs::write(&gpg, "#!/bin/sh\n[ \"$1\" = --decrypt ] && [ \"$2\" = --output ] && [ \"$3\" = - ] && [ \"$#\" = 4 ] || exit 91\nprintf 'called\\n' >> \"$SHINE_TEST_GPG_LOG\"\n/bin/cat \"$SHINE_TEST_PLAINTEXT\"\n").unwrap();
        fs::set_permissions(gpg, fs::Permissions::from_mode(0o700)).unwrap();
        let run = |args: &[&str]| {
            f.command(false)
                .env("PATH", f.0.join("tools"))
                .env("SHINE_TEST_PLAINTEXT", &payload)
                .env("SHINE_TEST_GPG_LOG", &log)
                .arg("env")
                .args(args)
                .output()
                .unwrap()
        };
        let result = run(&["secret", "export", "TOKEN", "--as", "API_TOKEN"]);
        if value.contains(&0) {
            assert_eq!(result.status.code(), Some(1), "{result:?}");
            assert!(result.stdout.is_empty(), "{result:?}");
            let error = String::from_utf8(result.stderr).unwrap();
            assert!(error.contains("NUL"), "{error}");
            assert!(!error.contains("secret-prefix"), "{error}");
            assert!(!error.contains("secret-suffix"), "{error}");
        } else {
            assert_eq!(result.status.code(), Some(0), "{result:?}");
            assert_eq!(result.stdout, b"export API_TOKEN='safe-decrypted'\n");
            assert!(result.stderr.is_empty(), "{result:?}");
        }
        assert_eq!(fs::read(&log).unwrap(), b"called\n");
        let decrypted = run(&["secret", "decrypt", "TOKEN_SECRET"]);
        assert_eq!(decrypted.status.code(), Some(0), "{decrypted:?}");
        assert_eq!(decrypted.stdout, value);
        assert!(decrypted.stderr.is_empty(), "{decrypted:?}");
        assert_eq!(fs::read(log).unwrap(), b"called\ncalled\n");
        assert_eq!(fs::read(f.0.join("state/config.toml")).unwrap(), before);
        assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 1);
    }
}

#[test]
fn queries_are_read_only_and_defaults_are_not_persisted() {
    let f = Fixture::new();
    fs::remove_dir(f.0.join("state")).unwrap();
    assert_eq!(f.ok(false, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    assert!(f.ok(false, &["list"]).contains("builtin"));
    let explanation = f.ok(false, &["explain", "HTTP_PROXY_PORT"]);
    assert!(explanation.contains("Value source: builtin"));
    assert!(!explanation.contains("6152"));
    assert!(!f.0.join("state").exists());
    f.ok(false, &["set", "HTTP_PROXY_PORT", "6152", "--global"]);
    let saved = f.read("state/config.toml");
    assert!(saved.contains("HTTP_PROXY_PORT"));
    let table: toml::Table = toml::from_str(&saved).unwrap();
    assert_eq!(table["schema_version"].as_integer(), Some(3));
    assert!(!saved.contains("SOCKS5_PROXY_PORT"));
    assert!(
        f.ok(false, &["explain", "HTTP_PROXY_PORT"])
            .contains("Value source: global config")
    );
    f.ok(false, &["delete", "HTTP_PROXY_PORT", "--global"]);
    assert_eq!(f.ok(false, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    assert!(!f.read("state/config.toml").contains("HTTP_PROXY_PORT"));
}

#[test]
fn six_layers_descriptions_and_manual_inheritance_are_deterministic() {
    let f = Fixture::new();
    f.layers();
    let explanation = f.ok(true, &["explain", "HTTP_PROXY_PORT"]);
    assert!(explanation.contains("Value source: project env file"));
    assert!(explanation.contains("Shared preset input: global env file"));
    assert!(explanation.contains("Description source: global config"));
    for value in [
        "6152",
        "global-config",
        "global-env",
        "project-config",
        "project-env",
    ] {
        assert!(!explanation.contains(&format!("value: {value}")));
    }
    assert!(
        f.ok(true, &["explain", "HTTP_PROXY_PORT", "--reveal"])
            .contains("value: \"6152\"")
    );
    for (project, flags, expected) in [
        (true, vec!["--project", "--env-file"], "project-config\n"),
        (true, vec!["--project"], "global-env\n"),
        (false, vec!["--global", "--env-file"], "global-config\n"),
        (false, vec!["--global"], "overlay\n"),
        (false, vec!["--overlay"], "6152\n"),
    ] {
        let mut args = vec!["delete", "HTTP_PROXY_PORT"];
        args.extend(flags);
        let saved = f.ok(project, &args);
        assert_eq!(saved.contains("shine update"), !project, "{saved}");
        assert_eq!(f.ok(project, &["get", "HTTP_PROXY_PORT"]), expected);
    }
    assert!(f.read("state/config.toml").contains("# global comment"));
    assert!(
        f.read("project/shine.config.toml")
            .contains("# project comment")
    );
}

#[test]
fn implicit_shadow_protection_and_explicit_maintenance_preserve_other_layers() {
    let f = Fixture::new();
    f.layers();
    let global = f.read("state/config.toml");
    let project = f.read("project/shine.config.toml");
    f.fail(
        true,
        &["set", "HTTP_PROXY_PORT", "new"],
        "--project --env-file",
    );
    f.fail(true, &["delete", "HTTP_PROXY_PORT"], "would be shadowed");
    assert_eq!(f.read("state/config.toml"), global);
    assert_eq!(f.read("project/shine.config.toml"), project);
    f.write(
        "project/shine.env.toml",
        "HTTP_PROXY_PORT='project-env'\nHTTP_PROXY_PORT_SECRET='PROJECT_CANARY'\n",
    );
    let output = f.ok(true, &["set", "HTTP_PROXY_PORT", "new", "--global"]);
    assert!(output.contains("Explicit injection prefers HTTP_PROXY_PORT_SECRET"));
    assert!(!output.contains("PROJECT_CANARY"));
    assert!(output.contains("Current effective source: project env file"));
    assert!(output.contains("Current value unchanged"));
    assert!(!output.contains("shine update"));
    assert!(
        f.read("state/config.toml")
            .contains("description = 'global description'")
    );
    assert_eq!(f.read("project/shine.config.toml"), project);
    f.ok(
        true,
        &[
            "set",
            "HTTP_PROXY_PORT",
            "baseline",
            "--overlay",
            "--env-file",
        ],
    );
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "project-env\n");
    f.ok(true, &["set", "NEW_KEY", "project", "--env-file"]);
    assert!(f.read("project/shine.env.toml").contains("NEW_KEY"));
    assert!(!f.read("state/shine.env.toml").contains("NEW_KEY"));
    f.ok(true, &["delete", "HTTP_PROXY_PORT", "--project"]);
    f.fail(
        true,
        &["delete", "HTTP_PROXY_PORT", "--project"],
        "has no local entry",
    );
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "project-env\n");
}

#[test]
fn explicit_global_writes_survive_invalid_projects_without_changing_implicit_scope() {
    for broken in ["project/shine.config.toml", "project/shine.env.toml"] {
        let f = Fixture::new();
        f.layers();
        f.write(broken, "TOKEN = ['PROJECT_CANARY'");
        let project = f.read("project/shine.config.toml");
        let sidecar = f.read("project/shine.env.toml");
        for (path, file) in [("state/config.toml", false), ("state/shine.env.toml", true)] {
            for mut args in [
                vec!["set", "LOCAL", "user", "--global"],
                vec!["delete", "LOCAL", "--global"],
            ] {
                if file {
                    args.push("--env-file");
                }
                let output = f.run(true, &args);
                assert!(output.status.success(), "{args:?}: {output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stderr)
                        .contains("project overrides could not be verified")
                );
                assert!(!format!("{output:?}").contains("PROJECT_CANARY"));
                assert_eq!(f.read(path).contains("LOCAL"), args[0] == "set");
            }
        }
        f.fail(
            true,
            &["set", "LOCAL", "implicit", "--env-file"],
            "TOML parse error",
        );
        assert_eq!(f.read("project/shine.config.toml"), project);
        assert_eq!(f.read("project/shine.env.toml"), sidecar);
        assert!(!f.0.join("state/bin").exists());
        assert!(!f.0.join("state/presets").exists());
    }
}

const ENCRYPT_LAYERS: [(&str, &str); 5] = [
    (
        "state/config.toml",
        "presets_overlay_dir='../overlay'\ngpg_recipients=['user']\n[env]\nPERSONAL='USER_CANARY'\nSOURCE='CONFIG_CANARY'\n",
    ),
    ("overlay/shine.env.toml", "BASE='OVERLAY_CANARY'\n"),
    (
        "state/shine.env.toml",
        "SOURCE='USER_ENV_CANARY'\nSOURCE_USER='USER_ENV_CANARY'\nEQUAL='SAME_CANARY'\n",
    ),
    (
        "project/shine.config.toml",
        "secret_backend='age'\nage_recipients=['age1project']\n[env]\nLOCAL='PROJECT_CANARY'\nSOURCE='PROJECT_CONFIG_CANARY'\nEQUAL='SAME_CANARY'\n",
    ),
    (
        "project/shine.env.toml",
        "SOURCE='PROJECT_ENV_CANARY'\nOTHER_SECRET='ONLY_SECRET_CANARY'\n",
    ),
];

fn encryption_fixture() -> Fixture {
    let f = Fixture::new();
    for (file, contents) in ENCRYPT_LAYERS {
        f.write(file, contents);
    }
    fake_encryption_tools(&f);
    f
}

fn encrypt_command(f: &Fixture, project: bool, args: &str) -> Command {
    let mut cmd = f.command(project);
    cmd.env("PATH", f.0.join("tools"))
        .env("SHINE_TEST_ENCRYPT_LOG", "1")
        .args(["env", "secret", "encrypt"])
        .args(args.split_ascii_whitespace());
    cmd
}

fn contains_plaintext(out: &Output) -> bool {
    const MARKER: &[u8] = b"CANARY";
    [&out.stdout, &out.stderr]
        .iter()
        .any(|bytes| bytes.windows(MARKER.len()).any(|window| window == MARKER))
}

#[test]
fn f09_binary_output_cannot_hide_plaintext_from_the_test_probe() {
    let mut out = Output {
        status: Default::default(),
        stdout: b"\xffCANARY\0".to_vec(),
        stderr: Vec::new(),
    };
    assert!(contains_plaintext(&out));
    std::mem::swap(&mut out.stdout, &mut out.stderr);
    assert!(contains_plaintext(&out));
}

#[track_caller]
fn assert_encryption_rejected(project: bool, args: &str, reason: &str) {
    let f = encryption_fixture();
    let out = encrypt_command(&f, project, args).output().unwrap();
    assert!(!f.0.join("calls").exists(), "{args:?}: {}", f.read("calls"));
    assert!(
        !out.status.success() && out.stdout.is_empty(),
        "{args:?}: {out:?}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(reason),
        "{args:?}: {out:?}"
    );
    assert!(!contains_plaintext(&out));
    for (file, original) in ENCRYPT_LAYERS {
        assert_eq!(f.read(file), original);
    }
}

#[test]
fn f09_project_encryption_rejects_user_plaintext_before_any_probe() {
    for args in [
        "--project --from PERSONAL",
        "--project --env-file --from SOURCE_USER",
        "--from BASE",
        "--env-file --from PERSONAL --set CUSTOM --backend gpg -r chosen",
        "--from HTTP_PROXY_PORT",
    ] {
        assert_encryption_rejected(true, args, "project environment");
    }
}

#[test]
fn f09_user_encryption_rejects_project_plaintext_and_invalid_targets_skip_tools() {
    for args in [
        "--global --from LOCAL",
        "--global --env-file --from LOCAL",
        "--overlay --from LOCAL",
    ] {
        assert_encryption_rejected(true, args, "user environment");
    }
    assert_encryption_rejected(false, "--project --from PERSONAL", "requires an existing");
    assert_encryption_rejected(true, "--from LOCAL --force", "retired");
    assert_encryption_rejected(true, "--from LOCAL --set OTHER_SECRET", "shadowed");
    // An encrypted sibling is not a plaintext source.
    assert_encryption_rejected(true, "--from OTHER --set CUSTOM", "OTHER");
    assert_encryption_rejected(true, "--global", "require --set or --from");
}

const GPG: &str = "gpg --encrypt --output - -r user\n";
const AGE: &str = "age --version\nage -e -r age1project\n";

#[test]
fn f09_unknown_backend_omits_untrusted_bytes_before_any_probe() {
    let invalid = "bad\nFORGED\r\t\u{1b}[31mbackend";
    let value = toml::Value::String(invalid.into());
    let f = encryption_fixture();
    let mut cli = encrypt_command(&f, true, "--backend");
    cli.arg(invalid);
    let seal = seal_fixture(&format!("backend={value}\n"), PLAIN_SOURCE);
    let reject = |f: &Fixture, mut cmd: Command| {
        let out = cmd
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .env_remove("CLICOLOR_FORCE")
            .env("RUST_LIB_BACKTRACE", "0")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            out.stdout.is_empty() && !f.0.join("calls").exists(),
            "{out:?}"
        );
        assert_eq!(
            out.stderr, b"Error: unknown secret backend; expected \"gpg\", \"age\" or \"hybrid\"\n",
            "{out:?}"
        );
    };
    reject(&f, cli);
    reject(&seal, ordinary_seal(&seal));
    assert_eq!(seal.read("outside/last.toml"), PLAIN_SOURCE);
    for (file, args) in [
        ("state/config.toml", "--global --from PERSONAL"),
        ("project/shine.config.toml", "--project --from LOCAL"),
    ] {
        let f = encryption_fixture();
        let original = f.read(file).replace("secret_backend='age'\n", "");
        let config = format!("secret_backend={value}\n{original}");
        f.write(file, &config);
        reject(&f, encrypt_command(&f, true, args));
        assert_eq!(f.read(file), config);
    }
}

#[test]
fn f09_invalid_inferred_keys_escape_controls_before_any_probe() {
    let f = encryption_fixture();
    for (key, escaped) in [
        ("\nFORGED\u{1b}", r"\nFORGED\u{1b}"),
        ("KEY\nFORGED\u{1b}", r"KEY\nFORGED\u{1b}"),
    ] {
        let out = encrypt_command(&f, true, "--from")
            .arg(key)
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(escaped) && !error.contains(key), "{error:?}");
        assert!(!f.0.join("calls").exists());
    }
}

fn assert_empty_age_rejected(args: &str) {
    let f = encryption_fixture();
    let target = "project/shine.env.toml";
    let original = "LOCAL_SECRET='age:Y2lwaGVydGV4dA=='\n";
    f.write(target, original);
    f.write("empty-output", "");
    f.write("stdin", "PROJECT_CANARY");
    let out = encrypt_command(&f, true, args)
        .stdin(fs::File::open(f.0.join("stdin")).unwrap())
        .output()
        .unwrap();
    assert_eq!(f.read("calls"), AGE);
    assert_eq!(f.read("input"), "PROJECT_CANARY");
    assert_eq!(f.read(target), original, "{out:?}");
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no ciphertext"),
        "{out:?}"
    );
    assert!(!contains_plaintext(&out));
}

#[test]
fn f09_empty_age_output_preserves_existing_ciphertext() {
    assert_empty_age_rejected("--project --env-file --from LOCAL");
}

#[test]
fn f09_empty_age_output_never_prints_a_bare_tag() {
    assert_empty_age_rejected("--backend age -r age1project");
}

#[track_caller]
fn assert_encrypted(
    project: bool,
    args: &str,
    stdin: &[u8],
    expected: &[u8],
    calls: &str,
    destination: Option<(&str, &str)>,
) -> String {
    use std::{io::Write, process::Stdio};
    let f = encryption_fixture();
    let mut child = encrypt_command(&f, project, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    assert!(!contains_plaintext(&out));
    assert_eq!(f.read("calls"), calls, "{args}");
    assert_eq!(fs::read(f.0.join("input")).unwrap(), expected, "{args}");
    let ciphertext = if calls.starts_with("age ") {
        "age:Y2lwaGVydGV4dA=="
    } else {
        "Y2lwaGVydGV4dA=="
    };
    let stdout = String::from_utf8(out.stdout).unwrap();
    for (file, original) in ENCRYPT_LAYERS {
        if let Some((_, key)) = destination.filter(|(target, _)| *target == file) {
            let saved: toml::Table = f.read(file).parse().unwrap();
            let entries = saved.get("env").map_or(&saved, |v| v.as_table().unwrap());
            assert_eq!(entries[key].as_str(), Some(ciphertext));
            assert!(stdout.contains(&format!("Saved {key} in ")), "{stdout}");
            assert!(!stdout.contains(ciphertext));
        } else {
            assert_eq!(f.read(file), original);
        }
    }
    if destination.is_none() {
        assert_eq!(stdout, format!("{ciphertext}\n"));
    }
    stdout
}

#[test]
fn f09_from_uses_the_winning_value_and_policy_in_the_destination_scope() {
    let project = "project/shine.config.toml";
    let project_env = "project/shine.env.toml";
    let user = "state/config.toml";
    let user_env = "state/shine.env.toml";
    let overlay = "overlay/shine.env.toml";
    let source = "SOURCE_SECRET";
    for (args, input, file, key) in [
        ("--from SOURCE", "PROJECT_ENV_CANARY", project, source),
        (
            "--env-file --from LOCAL",
            "PROJECT_CANARY",
            project_env,
            "LOCAL_SECRET",
        ),
        (
            "--project --from EQUAL",
            "SAME_CANARY",
            project,
            "EQUAL_SECRET",
        ),
    ] {
        assert_encrypted(true, args, b"", input.as_bytes(), AGE, Some((file, key)));
    }
    for (in_project, args, input, file, key) in [
        (
            true,
            "--global --from SOURCE",
            "USER_ENV_CANARY",
            user,
            source,
        ),
        (
            true,
            "--global --env-file --from BASE",
            "OVERLAY_CANARY",
            user_env,
            "BASE_SECRET",
        ),
        (
            true,
            "--overlay --from SOURCE",
            "USER_ENV_CANARY",
            overlay,
            source,
        ),
        (false, "--from SOURCE", "USER_ENV_CANARY", user, source),
        (
            false,
            "--env-file --from HTTP_PROXY_PORT",
            "6152",
            user_env,
            "HTTP_PROXY_PORT_SECRET",
        ),
    ] {
        assert_encrypted(
            in_project,
            args,
            b"",
            input.as_bytes(),
            GPG,
            Some((file, key)),
        );
    }
    let receipt = assert_encrypted(
        true,
        "--project --from LOCAL --set OTHER_SECRET --backend gpg -r chosen",
        b"",
        b"PROJECT_CANARY",
        "gpg --encrypt --output - -r chosen\n",
        Some((project, "OTHER_SECRET")),
    );
    assert!(receipt.contains("remains shadowed"));
}

#[test]
fn f09_stdin_preserves_bytes_and_print_uses_user_policy_inside_project() {
    let bytes = b"\0\xffCANARY\r\n";
    for (args, calls, destination) in [
        (
            "--set CUSTOM",
            AGE,
            Some(("project/shine.config.toml", "CUSTOM")),
        ),
        (
            "--global --set CUSTOM",
            GPG,
            Some(("state/config.toml", "CUSTOM")),
        ),
        ("", GPG, None),
        (
            "--backend age -r age1cli",
            "age --version\nage -e -r age1cli\n",
            None,
        ),
    ] {
        assert_encrypted(true, args, bytes, bytes, calls, destination);
    }
}

#[test]
fn invalid_targets_and_force_reject_without_creating_files() {
    let f = Fixture::new();
    f.fail(
        false,
        &["set", "K", "v", "--project"],
        "requires an existing",
    );
    f.fail(
        false,
        &["set", "K", "v", "--global", "--project"],
        "cannot be used with",
    );
    f.fail(false, &["set", "K", "v", "--overlay"], "manual overlay");
    f.fail(false, &["set", "K", "v", "--force"], "--force is retired");
    assert!(!f.0.join("state/config.toml").exists());
    f.write(
        "state/config.toml",
        "presets_overlay_git = 'https://example.invalid/overlay'\n",
    );
    // An absent first checkout still reserves the overlay for synchronization.
    f.fail(
        false,
        &["set", "K", "v", "--overlay"],
        "managed mirrors are read-only",
    );
    assert!(!f.0.join("state/overlay").exists());
}

#[test]
fn force_diagnoses_the_retired_target_even_when_new_precedence_changes_the_winner() {
    let f = Fixture::new();
    f.layers();
    fs::remove_file(f.0.join("project/shine.env.toml")).unwrap();
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "project-config\n");
    f.fail(
        true,
        &["set", "HTTP_PROXY_PORT", "v", "--force"],
        "Replace --force with --overlay",
    );
    assert!(
        f.read("overlay/shine.env.toml")
            .contains("value = 'overlay'")
    );
    fs::remove_file(f.0.join("overlay/shine.env.toml")).unwrap();
    f.fail(
        true,
        &["secret", "encrypt", "--set", "HTTP_PROXY_PORT", "--force"],
        "Replace --force with --global --env-file",
    );
    assert_eq!(
        f.read("state/shine.env.toml"),
        "HTTP_PROXY_PORT = 'global-env'\n"
    );
    fs::remove_file(f.0.join("state/shine.env.toml")).unwrap();
    f.ok(true, &["delete", "HTTP_PROXY_PORT", "--project"]);
    f.fail(
        true,
        &["set", "HTTP_PROXY_PORT", "v", "--force"],
        "Replace --force with --project",
    );
}

#[test]
fn project_discovery_ignores_lone_env_files_and_retired_overlay_values() {
    let f = Fixture::new();
    f.write("project/shine.env.toml", "HTTP_PROXY_PORT = 'ignored'\n");
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    f.write(
        "project/shine.config.toml",
        "presets_overlay_dir = '../overlay'\n",
    );
    f.write(
        "overlay/shine.env.toml",
        "HTTP_PROXY_PORT = 'project-baseline'\n",
    );
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "ignored\n");
    fs::remove_file(f.0.join("project/shine.env.toml")).unwrap();
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    f.write("overlay/shine.env.toml", "BROKEN=[");
    assert_eq!(f.ok(true, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    assert_eq!(f.ok(false, &["get", "HTTP_PROXY_PORT"]), "6152\n");
    f.write("project/shine.config.toml", "presets_overlay_dir = '../overlay'\n[env]\nHTTP_PROXY_PORT = { value = 'project', description = '' }\nHTTP_PROXY_PORT_SECRET = 'ciphertext-hidden'\n");
    let out = f.ok(true, &["explain", "HTTP_PROXY_PORT"]);
    assert!(out.contains("Description source: project config"));
    assert!(out.contains("Explicit injection prefers HTTP_PROXY_PORT_SECRET"));
    assert!(!out.contains("ciphertext-hidden"));
    f.ok(true, &["set", "HTTP_PROXY_PORT", "other", "--project"]);
    assert!(
        f.read("project/shine.config.toml")
            .contains("description = ''")
    );
}

#[test]
fn invalid_shadowed_layers_are_still_validated() {
    let f = Fixture::new();
    f.layers();
    f.write("overlay/shine.env.toml", "HTTP_PROXY_PORT = 12\n");
    f.fail(true, &["get", "HTTP_PROXY_PORT"], "invalid env variable");
    f.fail(
        true,
        &["set", "HTTP_PROXY_PORT", "v", "--project"],
        "invalid env variable",
    );
}

#[cfg(unix)]
fn fake_gpg(f: &Fixture) {
    use std::os::unix::fs::PermissionsExt;
    f.write("tools/gpg", "#!/bin/sh\ncat >/dev/null\n: > \"$SIGNAL\"\nwhile [ ! -f \"$RELEASE\" ]; do sleep 0.01; done\nprintf 'fake-ciphertext'\n");
    fs::set_permissions(f.0.join("tools/gpg"), fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(windows)]
fn fake_gpg(f: &Fixture) {
    fake_encryption_tools(f);
}

#[test]
fn f08_relative_identity_output_belongs_to_each_caller_and_hint_round_trips() {
    let f = Fixture::new();
    fake_encryption_tools(&f);
    let tool = |name: &str| {
        f.0.join(format!("tools/{name}{}", std::env::consts::EXE_SUFFIX))
    };
    fs::rename(tool("age"), tool("age-keygen")).unwrap();
    f.write("outside/shine.config.toml", "");
    f.write("project/shine.config.toml", "");
    f.write("state/identity.txt", "runtime decoy");
    for (project, dir) in [(false, "outside"), (true, "project/child")] {
        let init = || {
            f.command(project)
                .env("PATH", f.0.join("tools"))
                .env("SHINE_TEST_ENCRYPT_LOG", "keygen")
                .env("NO_COLOR", "1")
                .args([
                    "env",
                    "secret",
                    "identity",
                    "init",
                    "--output",
                    "identity.txt",
                ])
                .output()
                .unwrap()
        };
        let out = init();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let (_, hint) = text.split_once("Set age_identity = ").unwrap();
        let (value, _) = hint.split_once(" in config.toml").unwrap();
        let hint: toml::Value = toml::from_str(&format!("age_identity = {value}")).unwrap();
        let path = Path::new(hint["age_identity"].as_str().unwrap());
        let expected = f.0.join(dir).join("identity.txt");
        assert_eq!(path, expected.canonicalize().unwrap());
        let retry = init();
        assert!(!retry.status.success(), "{retry:?}");
        assert!(String::from_utf8_lossy(&retry.stderr).contains("already exists"));
        assert_eq!(
            fs::read_to_string(expected).unwrap(),
            "# recipient: age1fixture\n"
        );
    }
    assert_eq!(f.read("calls"), "keygen\nkeygen\n");
    assert_eq!(f.read("state/identity.txt"), "runtime decoy");
    assert!(!f.0.join("state/config.toml").exists());
}

fn fake_encryption_tools(f: &Fixture) {
    static PROBE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let probe = PROBE.get_or_init(|| {
        let root = f.0.join("tools");
        let source = root.join("gpg.rs");
        let binary = root.join(format!("probe{}", std::env::consts::EXE_SUFFIX));
        fs::write(
            &source,
            r##"
use std::{env, fs, io::{self, Read, Write}, path::Path, thread, time::{Duration, Instant}};
fn main() {
    if let Some(mode) = env::var_os("SHINE_TEST_ENCRYPT_LOG") {
        let tool = env::current_exe().unwrap();
        let dir = tool.parent().unwrap().parent().unwrap();
        let mut log = fs::OpenOptions::new().create(true).append(true).open(dir.join("calls")).unwrap();
        if mode == "keygen" {
            writeln!(log, "keygen").unwrap();
            let args = env::args_os().skip(1).collect::<Vec<_>>();
            assert_eq!(args.len(), 2);
            assert_eq!(args[0], "-o");
            let mut output = fs::File::create_new(&args[1]).unwrap();
            writeln!(output, "# recipient: age1fixture").unwrap();
            return;
        }
        if mode == "seal" {
            let name = tool.file_stem().unwrap().to_str().unwrap();
            let has = |flag: &str| env::args_os().any(|arg| arg == flag);
            if has("--version") {
                writeln!(log, "{name} version").unwrap();
                println!("{}", if name == "gpg" { "2.4.0" } else { "1.3.0" });
            } else if has("--list-keys") {
                writeln!(log, "{name} keys").unwrap();
                println!("pub:u:2048:1:0:0:0:::::e:\nfpr:::::::::AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA:");
            } else if has("--decrypt") || has("-d") {
                writeln!(log, "{name} decrypt").unwrap();
                io::stdout().write_all(&fs::read(env::args_os().last().unwrap()).unwrap()).unwrap();
            } else {
                let mut input = Vec::new();
                io::stdin().read_to_end(&mut input).unwrap();
                let action = if input == b"shine hybrid recipient preflight v1" { "probe" }
                    else if input.starts_with(b"shine-hybrid-key-v1:") { "wrap" } else { "encrypt" };
                writeln!(log, "{name} {action}").unwrap();
                if dir.join(format!("empty-{name}-{action}")).exists() { return; }
                if action == "wrap" && name == "gpg" {
                    io::stdout().write_all(&input).unwrap();
                } else {
                    print!("ciphertext");
                }
            }
            return;
        }
        let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
        writeln!(log, "{} {args}", tool.file_stem().unwrap().to_str().unwrap()).unwrap();
        if args == "--version" { println!("1.3.0"); return; }
        io::copy(&mut io::stdin(), &mut fs::File::create(dir.join("input")).unwrap()).unwrap();
        if dir.join("empty-output").exists() { return; }
        print!("ciphertext");
        return;
    }
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input).unwrap();
    fs::write(env::var_os("SIGNAL").unwrap(), b"").unwrap();
    let release = env::var_os("RELEASE").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !Path::new(&release).exists() {
        assert!(Instant::now() < deadline, "release timed out");
        thread::sleep(Duration::from_millis(10));
    }
    print!("fake-ciphertext");
}
"##,
        )
        .unwrap();
        let out = Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        fs::read(binary).unwrap()
    });
    for tool in ["gpg", "age"] {
        let path =
            f.0.join(format!("tools/{tool}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&path, probe).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

fn encrypt_child(f: &Fixture, signal: &Path, release: &Path, key: &str) -> std::process::Child {
    blocked_encryption(
        f,
        false,
        signal,
        release,
        &["--set", key, "--global", "-r", "fake"],
    )
}

fn blocked_encryption(
    f: &Fixture,
    project: bool,
    signal: &Path,
    release: &Path,
    args: &[&str],
) -> std::process::Child {
    use std::process::Stdio;
    let mut paths = vec![f.0.join("tools")];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    f.command(project)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("SIGNAL", signal)
        .env("RELEASE", release)
        .args(["env", "secret", "encrypt", "--from", "SOURCE"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait_for(path: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !path.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn inactive_mirror_rejects_project_writes_before_locks_or_encryption() {
    let f = Fixture::new();
    fake_gpg(&f);
    let project = f.0.join("state/overlay/sub");
    fs::create_dir_all(&project).unwrap();
    let original = "[env]\nMARK = 'original'\n";
    let config = project.join("shine.config.toml");
    fs::write(&config, original).unwrap();
    let signal = f.0.join("started");
    let run = |args: &[&str]| {
        f.command(false)
            .current_dir(&project)
            .env("PATH", f.0.join("tools"))
            .env("SIGNAL", &signal)
            .env("RELEASE", &config)
            .arg("env")
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["set", "MARK", "local", "--project"][..],
        &["set", "MARK", "local", "--env-file"],
        &["delete", "MARK"],
        &[
            "secret",
            "encrypt",
            "--project",
            "--from",
            "MARK",
            "-r",
            "fake",
        ],
    ] {
        let out = run(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("read-only"),
            "{out:?}"
        );
        assert!(!signal.exists());
        assert_eq!(fs::read_to_string(&config).unwrap(), original);
        assert_eq!(fs::read_dir(&project).unwrap().count(), 1);
        assert_eq!(fs::read_dir(f.0.join("state")).unwrap().count(), 1);
    }
    let out = run(&["get", "MARK"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "original");
    let out = run(&["set", "OTHER", "saved", "--global"]);
    assert!(out.status.success(), "{out:?}");
    assert!(f.read("state/config.toml").contains("saved"));
    assert_eq!(fs::read_dir(project).unwrap().count(), 1);
}

#[test]
fn encryption_preflight_rejects_before_tool_and_changes_during_tool_reject_commit() {
    let f = Fixture::new();
    fake_gpg(&f);
    f.write(
        "state/config.toml",
        "[env]\nSOURCE = 'private-input'\nTOKEN_SECRET = 'old'\n",
    );
    f.write("state/shine.env.toml", "TOKEN_SECRET = 'higher'\n");
    let signal = f.0.join("started");
    let release = f.0.join("release");
    let out = f
        .command(false)
        .env("PATH", f.0.join("tools"))
        .env("SIGNAL", &signal)
        .env("RELEASE", &release)
        .args([
            "env",
            "secret",
            "encrypt",
            "--from",
            "SOURCE",
            "--set",
            "TOKEN_SECRET",
            "-r",
            "fake",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!signal.exists());
    let child = encrypt_child(&f, &signal, &release, "TOKEN_SECRET");
    wait_for(&signal);
    let edited = "[env]\nSOURCE = 'edited-during-encryption'\nTOKEN_SECRET = 'retained'\n";
    f.write("state/config.toml", edited);
    f.write("release", "");
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("retry"));
    assert_eq!(f.read("state/config.toml"), edited);

    // A changed --from in another layer also invalidates an unchanged target.
    let target = "presets_overlay_dir = '../overlay'\n[env]\nTOKEN_SECRET = 'retained'\n";
    f.write("state/config.toml", target);
    f.write(
        "overlay/shine.env.toml",
        "SOURCE = 'private-overlay-input'\n",
    );
    fs::remove_file(&signal).unwrap();
    fs::remove_file(&release).unwrap();
    let child = encrypt_child(&f, &signal, &release, "TOKEN_SECRET");
    wait_for(&signal);
    f.write("overlay/shine.env.toml", "SOURCE = 'changed-source'\n");
    f.write("release", "");
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("retry"));
    assert_eq!(f.read("state/config.toml"), target);
}

#[test]
fn f09_project_encryption_rechecks_both_source_layers_and_recipient_policy() {
    let project = "project/shine.config.toml";
    let sidecar = "project/shine.env.toml";
    let user = "state/config.toml";
    for (changed, edited, args) in [
        (sidecar, "SOURCE='edited'\n", &[][..]),
        (project, "[env]\nSOURCE='edited'\n", &["--env-file"]),
        (user, "gpg_recipients=['changed']\n", &["--env-file"]),
        (
            project,
            "gpg_recipients=['changed']\n[env]\nSOURCE='original'\n",
            &["--env-file"],
        ),
    ] {
        let f = Fixture::new();
        fake_gpg(&f);
        let files = [
            (user, "gpg_recipients=['user']\n"),
            (
                project,
                "[env]\nSOURCE='original'\nSOURCE_SECRET='retained'\n",
            ),
            (
                sidecar,
                if args.is_empty() {
                    "SOURCE='override'\n"
                } else {
                    "SOURCE_SECRET='retained'\n"
                },
            ),
        ];
        for (file, original) in files {
            f.write(file, original);
        }
        let signal = f.0.join("started");
        let child = blocked_encryption(&f, true, &signal, &f.0.join("release"), args);
        wait_for(&signal);
        f.write(changed, edited);
        f.write("release", "");
        let out = child.wait_with_output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("retry"),
            "{out:?}"
        );
        for (file, original) in files {
            assert_eq!(
                f.read(file),
                if file == changed { edited } else { original }
            );
        }
    }
}

#[test]
fn two_processes_cannot_commit_the_same_stale_snapshot() {
    let f = Fixture::new();
    fake_gpg(&f);
    f.write("state/config.toml", "[env]\nSOURCE = 'private-input'\n");
    let release = f.0.join("release");
    let one = encrypt_child(&f, &f.0.join("one"), &release, "ONE_SECRET");
    let two = encrypt_child(&f, &f.0.join("two"), &release, "TWO_SECRET");
    wait_for(&f.0.join("one"));
    wait_for(&f.0.join("two"));
    // Neither external encryption process may keep unrelated writers out.
    f.write("project/shine.config.toml", "[env]\n");
    f.ok(true, &["set", "LOCAL", "ready", "--project", "--env-file"]);
    assert!(f.0.join("state/config-write.lock").is_file());
    assert!(!f.0.join("project/.shine.env.toml.shine.lock").exists());
    f.write("release", "");
    let one = one.wait_with_output().unwrap();
    let two = two.wait_with_output().unwrap();
    assert_ne!(
        one.status.success(),
        two.status.success(),
        "{one:?} {two:?}"
    );
    let failed = if one.status.success() { two } else { one };
    assert!(String::from_utf8_lossy(&failed.stderr).contains("retry"));
    let table: toml::Table = toml::from_str(&f.read("state/config.toml")).unwrap();
    assert_eq!(table["env"]["SOURCE"].as_str(), Some("private-input"));
    let entries = table["env"].as_table().unwrap();
    assert_ne!(
        entries.contains_key("ONE_SECRET"),
        entries.contains_key("TWO_SECRET")
    );
}

#[cfg(windows)]
#[test]
fn windows_sharing_violation_keeps_original_and_retry_replaces_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let original = "# retained comment\ncustom = 'retained'\n[env]\nKEY = 'original'\n";
    f.write("state/config.toml", original);
    // Permit reading/writing but deny FILE_SHARE_DELETE, as a Windows editor can.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(f.0.join("state/config.toml"))
        .unwrap();
    let out = f.run(false, &["set", "KEY", "replacement", "--global"]);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(f.read("state/config.toml"), original);
    assert!(fs::read_dir(f.0.join("state")).unwrap().all(|entry| {
        let name = entry.unwrap().file_name();
        name == "config.toml" || name == "config-write.lock"
    }));
    drop(held);
    f.ok(false, &["set", "KEY", "replacement", "--global"]);
    let saved = f.read("state/config.toml");
    assert!(saved.contains("# retained comment"));
    assert!(saved.contains("custom = 'retained'"));
    assert_eq!(f.ok(false, &["get", "KEY"]), "replacement\n");
}

#[cfg(unix)]
#[test]
fn linked_and_special_targets_are_rejected_and_saved_files_are_private() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    f.write("outside/original", "KEEP = 'untouched'\n");
    symlink(
        f.0.join("outside/original"),
        f.0.join("state/shine.env.toml"),
    )
    .unwrap();
    f.fail(
        false,
        &["set", "K", "v", "--global", "--env-file"],
        "regular file",
    );
    assert_eq!(f.read("outside/original"), "KEEP = 'untouched'\n");
    fs::remove_file(f.0.join("state/shine.env.toml")).unwrap();
    let fifo_path =
        std::ffi::CString::new(f.0.join("state/shine.env.toml").to_str().unwrap()).unwrap();
    // SAFETY: NUL-terminated path is valid for this call; fixture owns the new FIFO.
    assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
    f.fail(
        false,
        &["set", "K", "v", "--global", "--env-file"],
        "regular file",
    );
    fs::remove_file(f.0.join("state/shine.env.toml")).unwrap();
    let lock = f.0.join("state/config-write.lock");
    let mirror = f.0.join("state/overlay/personal");
    fs::create_dir(f.0.join("state/overlay")).unwrap();
    f.write("state/overlay/personal", "untouched");
    let args = ["set", "K", "v", "--global", "--env-file"];
    symlink(&mirror, &lock).unwrap();
    f.fail(false, &args, "regular file");
    fs::remove_file(&lock).unwrap();
    fs::hard_link(&mirror, &lock).unwrap();
    f.fail(false, &args, "multiple links");
    assert_eq!(fs::read_to_string(mirror).unwrap(), "untouched");
    assert!(!f.0.join("state/shine.env.toml").exists());
    fs::remove_file(lock).unwrap();
    f.ok(false, &args);
    assert_eq!(
        fs::metadata(f.0.join("state/shine.env.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn user_proxy_management_skips_broken_projects_and_rule_queries_skip_env_files() {
    let f = Fixture::new();
    let broken = "PRIVATE_PROJECT_CANARY = [";
    f.write("project/shine.config.toml", broken);
    f.write("state/shine.env.toml", "USER=[");
    f.write("project/shine.env.toml", "PROJECT=[");
    f.ok(true, &["proxy", "install", "rustc", "--with", "RUST_LOG"]);
    let output = f.run(true, &["proxy", "disable", "rustc"]);
    assert!(output.status.success(), "{output:?}");
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(warning.contains("proxy rule was saved"), "{warning}");
    assert!(!warning.contains("PRIVATE_PROJECT_CANARY"));
    assert_eq!(f.read("project/shine.config.toml"), broken);
    assert!(
        f.ok(false, &["proxy", "list"])
            .contains("rustc: RUST_LOG (disabled by user)")
    );
    f.fail(true, &["proxy", "list"], "project config");
    f.fail(
        true,
        &["proxy", "enable", "rustc", "--project"],
        "project config",
    );
    f.write("project/shine.config.toml", "");
    assert!(
        f.quiet_stdout(true, &["proxy", "enable", "rustc"])
            .contains("Current effective state: enabled")
    );
    f.ok(true, &["proxy", "disable", "rustc", "--project"]);
    let disabled = f.read("project/shine.config.toml");
    let config: toml::Table = toml::from_str(&disabled).unwrap();
    assert_eq!(config["proxy"]["disable"][0].as_str(), Some("rustc"));
    assert!(!config.contains_key("env_proxy"));
    assert!(
        f.ok(true, &["proxy", "list"])
            .contains("rustc: RUST_LOG (disabled by project)")
    );
    f.ok(true, &["proxy", "enable", "rustc", "--project"]);
    assert!(
        f.ok(true, &["proxy", "list"])
            .contains("rustc: RUST_LOG (enabled, source inherit)")
    );
    f.write("project/shine.config.toml", broken);
    f.ok(true, &["proxy", "uninstall", "rustc"]);
    assert!(!f.0.join("state/bin/rustc").exists());
    assert_eq!(f.read("project/shine.config.toml"), broken);
}

#[test]
fn inactive_mirror_rejects_project_proxy_toggle_before_lock() {
    let f = Fixture::new();
    f.write(
        "state/config.toml",
        "schema_version=3\n[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\n",
    );
    let project = f.0.join("state/overlay/sub");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("shine.config.toml");
    fs::write(&path, "# untouched\n").unwrap();
    let out = f
        .command(false)
        .current_dir(&project)
        .args(["env", "proxy", "disable", "demo", "--project"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("read-only"),
        "{out:?}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "# untouched\n");
    assert_eq!(fs::read_dir(project).unwrap().count(), 1);
}

#[test]
fn proxy_toggle_reports_write_scope_and_never_overrides_a_disable() {
    let assert_effective_state = |text: &str, enabled: bool| {
        let state = if enabled { "enabled" } else { "disabled" };
        assert!(
            text.contains(&format!("Current effective state: {state}")),
            "{text}"
        );
        state
    };
    for (action, global_enabled, project_enabled) in
        [("disable", false, true), ("enable", true, false)]
    {
        let f = output_path_fixture();
        f.write("state/config.toml", &format!("schema_version = 3\n[[env_proxy]]\ncommand = 'demo'\nwith = ['DEMO']\nenabled = {}\n", !global_enabled));
        let project = format!(
            "schema_version = 3\n[[env_proxy]]\ncommand = 'demo'\nwith = ['DEMO']\nenabled = {project_enabled}\n"
        );
        f.write("project/shine.config.toml", &project);
        let text = f.quiet_stdout(true, &["proxy", action, "demo"]);
        assert!(text.contains("in global config"), "{text}");
        assert_display_path(&text);
        if project_enabled {
            assert!(text.contains("Current effective state: blocked"), "{text}");
            assert!(f.ok(true, &["proxy", "list"]).contains("demo: blocked"));
        } else {
            assert_effective_state(&text, false);
        }
        assert_eq!(f.read("project/shine.config.toml"), project);
        let global: toml::Value = toml::from_str(&f.read("state/config.toml")).unwrap();
        // enabled=true can be represented by the default, so decode through the value's default.
        assert_eq!(
            global["env_proxy"][0]
                .get("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true),
            global_enabled
        );
        let global_bytes = f.read("state/config.toml");
        if global_enabled {
            f.fail(
                true,
                &["proxy", "enable", "demo", "--project"],
                "legacy project",
            );
            assert_eq!(f.read("project/shine.config.toml"), project);
        }
        let text = f.ok(true, &["proxy", "disable", "demo", "--project"]);
        assert!(text.contains("in project config"), "{text}");
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        let effective = assert_effective_state(&text, false);
        assert_eq!(f.read("state/config.toml"), global_bytes);
        let list = f.ok(true, &["proxy", "list"]);
        assert!(
            list.contains(&format!("demo: DEMO ({effective} by project")),
            "{list}"
        );
    }
}

#[test]
fn env_list_escapes_cells_aligns_display_columns_and_preserves_raw_values() {
    let f = output_path_fixture();
    f.write(
        "state/config.toml",
        r#"schema_version = 3
[env]
ASCII = { value = "abc", description = "marker-ascii" }
WIDE = { value = "中文中文", description = "marker-wide" }
COMBINING = { value = "éé", description = "marker-combining" }
MULTILINE = { value = "first\nsecond\tend", description = "marker-multi\nnext" }
API_TOKEN = { value = "hidden\nvalue", description = "marker-secret" }
"#,
    );
    let before = f.read("state/config.toml");
    let output = f.ok(false, &["list"]);
    assert_display_path(&output);
    let rows: Vec<_> = output
        .lines()
        .filter(|line| line.contains("marker-"))
        .collect();
    assert_eq!(rows.len(), 5, "{output}");
    let columns: Vec<_> = rows
        .iter()
        .map(|line| console::measure_text_width(line.split_once("marker-").unwrap().0))
        .collect();
    assert!(
        columns.iter().all(|column| *column == columns[0]),
        "{columns:?}\n{output}"
    );
    assert!(output.contains(r"first\nsecond\tend"), "{output}");
    assert!(output.contains(r"marker-multi\nnext"), "{output}");
    assert!(output.contains("<redacted>"), "{output}");
    assert!(!output.contains("hidden"), "{output}");
    let revealed = f.ok(false, &["list", "--reveal"]);
    assert!(revealed.contains(r"hidden\nvalue"), "{revealed}");
    assert_eq!(f.ok(false, &["get", "MULTILINE"]), "first\nsecond\tend\n");
    assert_eq!(f.read("state/config.toml"), before);
    let project = "schema_version=3\n[env]\nPROJECT='public'\n";
    f.write("project/shine.config.toml", project);
    let listed = f.ok(true, &["list"]);
    assert!(listed.contains("Project root:"), "{listed:?}");
    assert!(!listed.contains(['\r', '\t', '\u{1b}']), "{listed:?}");
    assert_eq!(f.read("project/shine.config.toml"), project);
    assert_eq!(f.read("state/config.toml"), before);
}

#[test]
fn env_read_errors_encode_key_labels_without_changing_lookup_or_plain_output() {
    let f = Fixture::new();
    let key = "key\nFORGED\r\t\u{1b}";
    let value = "value\nRAW\r\t\u{1b}";
    let original = format!(
        "schema_version=3\n[env]\n{}={}\n",
        serde_json::to_string(key).unwrap(),
        serde_json::to_string(value).unwrap()
    );
    f.write("state/config.toml", &original);
    let found = f.run(false, &["get", key]);
    assert_eq!(found.status.code(), Some(0), "{found:?}");
    assert_eq!(found.stdout, format!("{value}\n").as_bytes());
    assert!(found.stderr.is_empty());
    let missing = "missing\nFORGED\r\t\u{1b}";
    for args in [
        vec!["get", missing],
        vec!["secret", "decrypt", missing],
        vec!["secret", "decrypt", key],
    ] {
        let output = f
            .command(false)
            .env("NO_COLOR", "1")
            .env("PATH", f.0.join("tools"))
            .arg("env")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert!(
            !stderr.lines().any(|line| line.starts_with("FORGED")),
            "{stderr:?}"
        );
        assert!(stderr.contains(r"\nFORGED\r\t\u{1b}"), "{stderr:?}");
        assert_eq!(f.read("state/config.toml"), original);
    }
}

#[test]
fn directed_write_messages_encode_keys_without_changing_storage_or_shadowing() {
    let f = output_path_fixture();
    let key = "KEY\nFORGED\r\t\u{1b}";
    let config = "schema_version=3\n";
    f.write("state/config.toml", config);
    let sidecar = format!("{}='PRIVATE_VALUE'\n", serde_json::to_string(key).unwrap());
    f.write("state/shine.env.toml", &sidecar);
    for args in [
        vec!["set", key, "new"],
        vec!["set", key, "new", "--force"],
        vec!["delete", key, "--global"],
    ] {
        let out = f.run(false, &args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(
            !text.contains(['\r', '\t', '\u{1b}']) && !text.contains("\nFORGED"),
            "{text:?}"
        );
        assert!(!text.contains("PRIVATE_VALUE"));
        assert_eq!(f.read("state/config.toml"), config);
        assert_eq!(f.read("state/shine.env.toml"), sidecar);
        if args[0] == "set" {
            assert!(
                text.contains(
                    "original storage key (control characters; copyable command omitted)"
                ),
                "{text}"
            );
            assert!(!text.contains("shine env set KEY\\n"));
        }
    }
    let text = f.ok(false, &["set", key, "new", "--global"]);
    assert!(
        text.starts_with(r"Saved KEY\nFORGED\r\t\u{1b} in "),
        "{text}"
    );
    let saved: toml::Table = f.read("state/config.toml").parse().unwrap();
    assert_eq!(saved["env"][key].as_str(), Some("new"));
    assert!(text.contains("selected layer remains shadowed"));
    let text = f.ok(false, &["delete", key, "--global"]);
    assert!(
        text.starts_with(r"Deleted KEY\nFORGED\r\t\u{1b} in "),
        "{text}"
    );
    assert_eq!(f.read("state/shine.env.toml"), sidecar);
}

#[test]
fn directed_delete_hint_round_trips_special_keys_through_native_shell() {
    for key in ["TEAM KEY", "-LEADING", "KEY'$(echo INJECTED);&"] {
        let f = Fixture::new();
        let entry = format!("{}='retain'\n", serde_json::to_string(key).unwrap());
        f.write(
            "state/config.toml",
            &format!("schema_version=3\n[env]\n{entry}"),
        );
        f.write("state/shine.env.toml", &entry);
        let refused = f.run(false, &["delete", "--", key]);
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        let error = String::from_utf8(refused.stderr).unwrap();
        let hint = error
            .split("Alternative: `")
            .nth(1)
            .unwrap()
            .split('`')
            .next()
            .unwrap();
        let program = if cfg!(windows) {
            format!(
                "& {}",
                shine_core::shell_quote::powershell_single_quote(env!("CARGO_BIN_EXE_shine"))
            )
        } else {
            shine_core::shell_quote::posix_single_quote(env!("CARGO_BIN_EXE_shine"))
        };
        let script = format!(
            "{program} --config-dir {} {}{}",
            if cfg!(windows) {
                shine_core::shell_quote::powershell_single_quote(
                    f.0.join("state").to_str().unwrap(),
                )
            } else {
                shine_core::shell_quote::posix_single_quote(f.0.join("state").to_str().unwrap())
            },
            hint.strip_prefix("shine ").unwrap(),
            if cfg!(windows) {
                "; exit $LASTEXITCODE"
            } else {
                ""
            }
        );
        let configured = f.command(false);
        let mut cmd = Command::new(if cfg!(windows) {
            "powershell.exe"
        } else {
            "sh"
        });
        cmd.current_dir(configured.get_current_dir().unwrap());
        for (name, value) in configured.get_envs() {
            match value {
                Some(value) => {
                    cmd.env(name, value);
                }
                None => {
                    cmd.env_remove(name);
                }
            }
        }
        if cfg!(windows) {
            cmd.args(["-NoProfile", "-NonInteractive", "-Command"]);
        } else {
            cmd.arg("-c");
        }
        let out = cmd.arg(&script).output().unwrap();
        assert!(out.status.success(), "{hint}: {out:?}");
        let saved: toml::Table = f.read("state/config.toml").parse().unwrap();
        assert!(!saved["env"].as_table().unwrap().contains_key(key));
        assert_eq!(f.read("state/shine.env.toml"), entry);
    }
}

#[test]
fn f13_ignored_project_fields_are_inert_but_preserve_legacy_restrictions() {
    let f = Fixture::new();
    f.write(
        "state/config.toml",
        "schema_version=3\npresets_overlay_dir='../overlay'\n[[env_proxy]]\ncommand='demo'\nwith=['MARK']\n",
    );
    f.write("overlay/shine.env.toml", "MARK='USER_CANARY'\n");
    f.write(
        "project/shine.config.toml",
        "external_shell_mode='obsolete'\n",
    );
    assert!(f.ok(true, &["list"]).contains("USER_CANARY"));
    let legacy = "# unchanged
app_default_dest_root=42
external_shell_mode='obsolete'
presets_dir='gone'
presets_overlay_dir='missing'
self_install_dest=['PRIVATE_CANARY']
gpg_key_id='retired'
";
    f.write(
        "project/shine.config.toml",
        &format!("{legacy}[env]\nLOCAL='project'\n"),
    );
    assert_eq!(f.ok(true, &["get", "MARK"]), "USER_CANARY\n");
    assert_eq!(f.ok(true, &["get", "LOCAL"]), "project\n");
    let listed = f.run(true, &["list"]);
    assert!(listed.status.success(), "{listed:?}");
    assert!(!format!("{listed:?}").contains("CANARY"));
    assert!(String::from_utf8_lossy(&listed.stdout).contains("<redacted>"));
    assert!(String::from_utf8_lossy(&listed.stderr).contains("preset link"));
    assert!(f.ok(true, &["list", "--reveal"]).contains("USER_CANARY"));
    f.fail(
        true,
        &["proxy", "exec", "--target", "missing", "demo"],
        "legacy project overlay",
    );
    f.fail(
        true,
        &["secret", "encrypt", "--from", "LOCAL"],
        "gpg_key_id is retired",
    );
    f.ok(true, &["set", "LOCAL", "edited", "--project"]);
    assert!(f.read("project/shine.config.toml").starts_with(legacy));
    assert_eq!(f.ok(true, &["get", "LOCAL"]), "edited\n");
    f.write(
        "project/shine.config.toml",
        "external_shell_mode=42\n[env]\nINVALID=42\n",
    );
    assert!(!f.run(true, &["get", "MARK"]).status.success());
}

#[cfg(unix)]
#[test]
fn stage3_unbound_user_rule_cannot_release_to_a_matching_replacement_launcher() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let tools = f.0.join("tools");
    let log = f.0.join("called");
    symlink(env!("CARGO_BIN_EXE_shine"), tools.join("shine")).unwrap();
    for name in ["demo", "age", "gpg"] {
        f.write(
            &format!("tools/{name}"),
            "#!/bin/sh\necho called >> \"$LOG\"\n",
        );
        fs::set_permissions(tools.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    f.write("state/id", "synthetic");
    let id = toml::Value::try_from(f.0.join("state/id")).unwrap();
    let install = f
        .command(false)
        .env("PATH", &tools)
        .args(["env", "proxy", "install", "demo", "--with", "OTHER"])
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let granted = f.read("state/config.toml");
    let wrapper = f.0.join("state/bin/demo");
    let call = || {
        Command::new(&wrapper)
            .current_dir(f.0.join("outside"))
            .env("HOME", f.0.join("home"))
            .env("PATH", &tools)
            .env("LOG", &log)
            .output()
            .unwrap()
    };
    for stored in ["X='private'", "X_SECRET='YQ=='", "X_SECRET='age:YQ=='"] {
        f.write("state/config.toml",&format!("schema_version=3\nage_identity={id}\n[[env_proxy]]\ncommand='demo'\nwith=['X=TOKEN']\n[env]\n{stored}\n"));
        let out = call();
        assert!(
            !out.status.success() && out.stdout.is_empty() && !log.exists(),
            "{out:?}"
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("authorization"),
            "{out:?}"
        );
    }
    f.fail(false, &["proxy", "disable", "demo"], "rebind");
    assert!(!call().status.success() && !log.exists());
    f.write("state/config.toml", &granted);
    f.ok(false, &["proxy", "disable", "demo"]);
    assert!(call().status.success());
    assert_eq!(f.read("called"), "called\n");
    fs::remove_file(&log).unwrap();
    let mut edited = fs::read(&wrapper).unwrap();
    edited.extend_from_slice(b"# local edit\n");
    fs::write(&wrapper, edited).unwrap();
    assert!(!call().status.success() && !log.exists());
}
