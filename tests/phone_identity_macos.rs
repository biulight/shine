//! Exercise the real macOS CLI without touching hardware or the user's config.
#![cfg(target_os = "macos")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const TAG: &str = "age1tag1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwgc25f05";

struct Fixture {
    root: PathBuf,
    original_config: String,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("shine-phone-cli-{}", uuid::Uuid::new_v4()));
        for dir in ["bin", "state/age", "project"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        // Isolate project discovery from any configuration above the temp tree.
        fs::write(root.join("project/shine.config.toml"), "").unwrap();
        // Seed the normal defaults so first-run initialization cannot obscure
        // whether the pairing command itself changed configuration.
        let default_env: std::collections::BTreeMap<_, _> =
            cli::config::DEFAULT_ENV_VARS.iter().copied().collect();
        let original_config = format!(
            "secret_backend = \"gpg\"\nage_recipients = [\"{TAG}\"]\n\n[env]\n{}",
            toml::to_string(&default_env).unwrap()
        );
        fs::write(root.join("state/config.toml"), &original_config).unwrap();
        fs::write(
            root.join("state/age/identity.txt"),
            "AGE-SECRET-KEY-1EXAMPLE\n",
        )
        .unwrap();
        fs::write(
            root.join("phone identity.txt"),
            format!("# recipient: {TAG}\nAGE-PLUGIN-PHONE-1EXAMPLE\n"),
        )
        .unwrap();
        let fixture = Self {
            root,
            original_config,
        };
        fixture.script(
            "age",
            "[ \"$1\" = --version ] || exit 11\nprintf 'v1.3.1\\n'\n",
        );
        fixture.script(
            "age-plugin-phone",
            r#"printf '%s\n' "$@" >> "$PHONE_TEST_ARGS"
printf x >> "$PHONE_TEST_CALLS"
[ "$PHONE_TEST_FAIL" != 1 ] || exit 2
printf '%s\n' "$PHONE_TEST_JSON"
"#,
        );
        fixture
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.root.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn edit_config_during_setup(&self, edit: &str) {
        self.script(
            "age-plugin-phone",
            &format!(
                r#"printf '%s\n' "$@" >> "$PHONE_TEST_ARGS"
printf x >> "$PHONE_TEST_CALLS"
printf '%s' {} > "$SHINE_CONFIG_DIR/config.toml" || exit 12
printf '%s\n' "$PHONE_TEST_JSON""#,
                shine_core::shell_quote::posix_single_quote(edit)
            ),
        );
    }

    fn setup_command(&self, extra: &[&str], fail: bool, recipient: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command
            .args(["env", "secret", "identity", "init", "--phone"])
            .args(extra)
            .current_dir(self.root.join("project"))
            .env_clear()
            .env("PATH", self.root.join("bin"))
            .env("SHINE_CONFIG_DIR", self.root.join("state"))
            .env("PHONE_TEST_ARGS", self.root.join("args"))
            .env("PHONE_TEST_CALLS", self.root.join("calls"))
            .env("PHONE_TEST_FAIL", if fail { "1" } else { "0" })
            .env(
                "PHONE_TEST_JSON",
                serde_json::json!({
                    "schema_version": 1,
                    "identity_path": self.root.join("phone identity.txt"),
                    "recipient": recipient,
                })
                .to_string(),
            )
            .stdin(Stdio::null());
        command
    }

    fn run(&self, extra: &[&str], fail: bool, recipient: &str) -> Output {
        self.setup_command(extra, fail, recipient).output().unwrap()
    }

    fn paired_args(&self, extra: &[&str]) -> String {
        let output = self.run(extra, false, TAG);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fs::read_to_string(self.root.join("calls")).unwrap(), "x");
        fs::read_to_string(self.root.join("args")).unwrap()
    }

    fn assert_config_unchanged(&self) {
        assert_eq!(
            fs::read_to_string(self.root.join("state/config.toml")).unwrap(),
            self.original_config
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn macos_phone_cli_appends_stub_and_preserves_existing_configuration() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.paired_args(&["--label", "Work Mac"]),
        "setup\n--label\nWork Mac\n--transport\nauto\n--json\n--recipient-type\ntag\n"
    );
    let config: toml::Value =
        toml::from_str(&fs::read_to_string(fixture.root.join("state/config.toml")).unwrap())
            .unwrap();
    assert_eq!(config["secret_backend"].as_str(), Some("gpg"));
    assert_eq!(config["age_recipients"][0].as_str(), Some(TAG));
    let paths =
        ["state/age/identity.txt", "phone identity.txt"].map(|path| fixture.root.join(path));
    assert_eq!(
        config["age_identities"],
        toml::Value::try_from(paths).unwrap()
    );
}

#[test]
fn f08_phone_pairing_preserves_default_after_blank_user_entries() {
    let fixture = Fixture::new();
    let config = fixture.root.join("state/config.toml");
    let initial = format!(
        "age_identity = '  '\nage_identities = ['', ' ']\n{}",
        fixture.original_config
    );
    fs::write(&config, &initial).unwrap();
    fixture.paired_args(&["--label", "Work Mac"]);
    let saved: toml::Value = toml::from_str(&fs::read_to_string(config).unwrap()).unwrap();
    let mut expected: toml::Value = toml::from_str(&initial).unwrap();
    for path in ["state/age/identity.txt", "phone identity.txt"] {
        expected["age_identities"]
            .as_array_mut()
            .unwrap()
            .push(toml::Value::try_from(fixture.root.join(path)).unwrap());
    }
    assert_eq!(saved, expected);
}

#[test]
fn macos_phone_cli_resolves_default_label_and_forwards_explicit_transport() {
    let fixture = Fixture::new();
    let args = fixture.paired_args(&["--transport", "adb", "--adb-serial", "device serial"]);
    let args: Vec<_> = args.lines().collect();
    assert_eq!(&args[..2], &["setup", "--label"]);
    assert!(!args[2].trim().is_empty() && args[2].len() <= 64);
    assert_eq!(
        &args[3..],
        &[
            "--transport",
            "adb",
            "--json",
            "--recipient-type",
            "tag",
            "--adb-serial",
            "device serial"
        ]
    );
}

#[test]
fn macos_phone_cli_failure_never_retries_or_updates_config() {
    for (fail, recipient) in [(true, TAG), (false, "age1tag1invalid")] {
        let fixture = Fixture::new();
        let output = fixture.run(&["--label", "Work Mac"], fail, recipient);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("pairing remains active"));
        assert_eq!(fs::read_to_string(fixture.root.join("calls")).unwrap(), "x");
        fixture.assert_config_unchanged();
    }
}

#[test]
fn phone_pairing_reports_manual_recovery_when_config_reload_fails() {
    for edit in [
        "age_identities = [\"PRIVATE_CANARY\"",
        "hybrid_decrypt_backend = \"PRIVATE_CANARY\"",
    ] {
        let fixture = Fixture::new();
        let config = fixture.root.join("state/config.toml");
        fs::write(&config, "age_identities = ['old-identity']\n").unwrap();
        let stub = fixture.root.join("phone identity.txt");
        let before = fs::read(&stub).unwrap();
        fixture.edit_config_during_setup(edit);
        let output = fixture.run(&["--label", "Work Mac"], false, TAG);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read(fixture.root.join("calls")).unwrap(), b"x");
        assert_eq!(fs::read_to_string(&config).unwrap(), edit);
        assert_eq!(fs::read(&stub).unwrap(), before);
        assert!(!fixture.root.join("state/config-write.lock").exists());

        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("pairing remains active; do not start another setup"));
        assert!(stderr.contains("config.toml") && stderr.contains("age_identities"));
        assert!(stderr.contains("default identity"));
        assert!(!stderr.to_ascii_lowercase().contains("private_canary"));
        assert!(!stderr.contains("old-identity") && !stderr.contains("AGE-PLUGIN-PHONE-"));
        let (_, value) = stderr.split_once("\n\n").unwrap();
        let snippet: toml::Table = format!("path = {value}").parse().unwrap();
        assert_eq!(snippet["path"].as_str(), stub.to_str());
    }
}

#[test]
fn f16_phone_preflights_config_before_pairing() {
    for blocker in ["config-write.lock", ".shine-overlay-clone-switch.json"] {
        let f = Fixture::new();
        let path = f.root.join("state").join(blocker);
        if blocker.ends_with(".lock") {
            fs::create_dir(path).unwrap();
        } else {
            fs::write(path, "pending").unwrap();
        }
        let output = f.run(&["--label", "Work Mac"], false, TAG);
        assert!(
            !output.status.success() && !f.root.join("calls").exists(),
            "{output:?}"
        );
        f.assert_config_unchanged();
    }
}

#[test]
fn f16_phone_pairing_rejects_a_replaced_runtime_before_reloading() {
    let f = Fixture::new();
    f.script(
        "age-plugin-phone",
        r#"printf x >> "$PHONE_TEST_CALLS"
/bin/mv "$SHINE_CONFIG_DIR" "$SHINE_CONFIG_DIR.previous" || exit 12
/bin/mkdir "$SHINE_CONFIG_DIR" || exit 13
/bin/cp "$SHINE_CONFIG_DIR.previous/config.toml" "$SHINE_CONFIG_DIR/config.toml" || exit 14
printf '%s\n' "$PHONE_TEST_JSON""#,
    );
    let output = f.run(&["--label", "Work Mac"], false, TAG);
    assert_eq!(fs::read(f.root.join("calls")).unwrap(), b"x");
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("pairing remains active; do not start another setup"),
        "{output:?}"
    );
    f.assert_config_unchanged();
    assert_eq!(
        fs::read_to_string(f.root.join("state.previous/config.toml")).unwrap(),
        f.original_config
    );
    assert!(!f.root.join("state/config-write.lock").exists());
}

#[test]
fn phone_pairing_preserves_identity_added_while_waiting_for_the_save_lock() {
    use std::time::{Duration, Instant};

    let fixture = Fixture::new();
    let state = fixture.root.join("state");
    let config = state.join("config.toml");
    let stub = fixture.root.join("phone identity.txt");
    let before = fs::read(&stub).unwrap();
    fs::write(
        &config,
        "schema_version=2\nage_identities = ['old-identity']\n",
    )
    .unwrap();
    let lock_path = state.join("config-write.lock");
    let lock = fs::File::create_new(&lock_path).unwrap();
    lock.try_lock().unwrap();
    let mut child = fixture
        .setup_command(&["--label", "Work Mac"], false, TAG)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // The CLI opens this lock only after reloading the user configuration.
    // Observe that exact file in the child instead of guessing when setup finished.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let opened = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-a", "-p", &child.id().to_string(), "-Ff", "--"])
            .arg(&lock_path)
            .output()
            .unwrap();
        if opened.status.success() && !opened.stdout.is_empty() {
            break;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            let _ = child.kill();
            let result = child.wait_with_output().unwrap();
            panic!("CLI did not open the held configuration lock: {opened:?} {result:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let edit = "schema_version=2\nage_identities = ['old-identity', 'concurrent']\n";
    fs::write(&config, edit).unwrap();
    drop(lock);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_to_string(&config).unwrap(), edit);
    assert_eq!(fs::read(&stub).unwrap(), before);
    assert_eq!(fs::read(fixture.root.join("calls")).unwrap(), b"x");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("pairing remains active; do not start another setup"));
    assert!(stderr.contains("could not save") && stderr.contains("if missing"));
    assert!(
        !stderr.contains("retry the command")
            && !stderr.contains("old-identity")
            && !stderr.contains("age_identities ="),
        "{stderr}"
    );
    let (_, value) = stderr.split_once("\n\n").unwrap();
    let repaired: toml::Table = format!("age_identities = ['old-identity', 'concurrent', {value}]")
        .parse()
        .unwrap();
    assert_eq!(repaired["age_identities"][2].as_str(), stub.to_str());
}

#[test]
fn phone_pairing_appends_to_the_configuration_edited_during_setup() {
    let fixture = Fixture::new();
    fixture.edit_config_during_setup("age_identities = ['concurrent']\nsecret_backend = 'age'\n");
    fixture.paired_args(&["--label", "Work Mac"]);
    let saved: toml::Table = fs::read_to_string(fixture.root.join("state/config.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(saved["secret_backend"].as_str(), Some("age"));
    assert_eq!(
        saved["age_identities"],
        toml::Value::try_from([
            PathBuf::from("concurrent"),
            fixture.root.join("phone identity.txt")
        ])
        .unwrap()
    );
}

#[test]
fn macos_phone_cli_preflight_uses_user_policy_even_in_project() {
    for project_override in [false, true] {
        let fixture = Fixture::new();
        if project_override {
            fs::write(
                fixture.root.join("project/shine.config.toml"),
                "age_identities = []\n",
            )
            .unwrap();
        } else {
            fixture.script("age", "printf 'v1.2.1\\n'\n");
        }
        let output = fixture.run(&["--label", "Work Mac"], false, TAG);
        if project_override {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                fs::read(fixture.root.join("project/shine.config.toml")).unwrap(),
                b"age_identities = []\n"
            );
            continue;
        }
        assert!(!output.status.success());
        assert!(!fixture.root.join("calls").exists());
        fixture.assert_config_unchanged();
    }
}
