//! H01–H07 use real installers and invoke their CLI protocols directly.
//! Running the generated shell scripts is a separate acceptance step.
use super::{CURRENT, Case};
use std::{
    env::consts::EXE_SUFFIX,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

#[cfg(windows)]
#[path = "proxy_windows.rs"]
mod windows;

const USER: &str = "runtime/config.toml";
const PROJECT: &str = "project/shine.config.toml";
const MANIFEST: &str = "runtime/proxy-manifest.toml";
const LEGACY: &str = "no joint authorization";
const PROJECT_MAPPING: &str = "legacy project proxy mapping cannot authorize injection";
const ALIAS: &str = "TOKEN=VALUE";

fn probe(root: &Path) -> &'static [u8] {
    static BINARY: OnceLock<Vec<u8>> = OnceLock::new();
    BINARY.get_or_init(|| {
        let file = root.join(format!("probe{EXE_SUFFIX}"));
        let result = Command::new("rustc")
            .args(["--edition", "2024", "tests/support/proxy_probe.rs", "-o"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        fs::read(file).unwrap()
    })
}

impl Case {
    fn proxy() -> Self {
        Self::proxy_fixture(Self::new())
    }

    fn proxy_fixture(case: Self) -> Self {
        case.write(USER, "schema_version=2\n[env]\nTOKEN_SECRET='YQ=='\n");
        case.write(PROJECT, "[env]\nOTHER='PRIVATE_CANARY_PROJECT'\n");
        case.write("events", "");
        for dir in ["A", "B"] {
            fs::create_dir(case.0.join(dir)).unwrap();
        }
        for path in [
            case.target("A"),
            case.target("B"),
            case.0.join(format!("tools/gpg{EXE_SUFFIX}")),
        ] {
            fs::write(&path, probe(&case.0)).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        case
    }

    fn historical() -> (Self, &'static Path) {
        static OLD: OnceLock<PathBuf> = OnceLock::new();
        let case = Self::proxy();
        let old = OLD.get_or_init(|| case.old_cli());
        (case, old)
    }

    fn target(&self, dir: &str) -> PathBuf {
        self.0.join(dir).join(format!("demo{EXE_SUFFIX}"))
    }

    fn cli(&self, binary: &Path, project: bool) -> Command {
        let mut cmd = self.command(binary, project);
        cmd.env("PROXY_TEST_EVENTS", self.0.join("events"));
        cmd
    }

    fn events(&self, expected: &str) {
        let log = fs::read_to_string(self.0.join("events")).unwrap();
        assert_eq!(log, expected);
        self.write("events", "");
    }

    fn launchers(&self) -> Vec<Vec<u8>> {
        let mut files = vec!["demo"];
        if cfg!(windows) {
            files.extend(["demo.cmd", "demo.ps1"]);
        }
        files
            .iter()
            .map(|name| fs::read(self.0.join("runtime/bin").join(name)).unwrap())
            .collect()
    }

    // Exclude coordination locks and the maintenance cache.
    fn installed(&self) -> (Vec<Vec<u8>>, Vec<u8>, Vec<u8>) {
        let mut files = self.launchers();
        files.push(fs::read(self.0.join(MANIFEST)).unwrap());
        (
            files,
            fs::read(self.0.join(USER)).unwrap(),
            fs::read(self.0.join(PROJECT)).unwrap(),
        )
    }

    fn install(&self, old: &Path, dir: &str, mapping: &str, project: bool) {
        // Have 2.x record its own schema bookkeeping first, so subsequent
        // migration can check the entire user file for unintended edits.
        if !self.0.join(MANIFEST).exists() {
            self.run(self.cli(old, false).args(["state", "migrate"]), 0);
            assert_eq!(
                self.table(USER)["last_cleared_schema_version"].as_integer(),
                Some(2)
            );
        }
        let mut cmd = self.cli(old, project);
        cmd.env("PATH", self.0.join(dir))
            .args(["env", "proxy", "install", "demo", "--with", mapping]);
        if project {
            cmd.arg("--project");
        }
        self.run(&mut cmd, 0);
        let config = self.table(if project { PROJECT } else { USER });
        let rule = &config["env_proxy"][0];
        assert_eq!(rule["command"].as_str(), Some("demo"));
        assert_eq!(rule["with"][0].as_str(), Some(mapping));
        let manifest = self.table(MANIFEST);
        assert_eq!(
            Path::new(manifest["entries"]["demo"].as_str().unwrap()),
            self.target(dir)
        );
        self.check_protocol("proxy exec --target");
        self.events("");
    }

    fn check_protocol(&self, protocol: &str) {
        for file in self.launchers() {
            assert!(std::str::from_utf8(&file).unwrap().contains(protocol));
        }
    }

    fn bind(&self, dir: &str) {
        self.bind_rule(dir, "inherit", &[]);
    }

    fn bind_rule(&self, dir: &str, source: &str, extra: &[&str]) {
        let project = fs::read(self.0.join(PROJECT)).unwrap();
        self.run(
            self.cli(Path::new(CURRENT), false)
                .env("PATH", self.0.join(dir))
                .args([
                    "env", "proxy", "install", "demo", "--with", ALIAS, "--source", source,
                ])
                .args(extra.iter().flat_map(|mapping| ["--with", *mapping]))
                .arg("--expect-target")
                .arg(self.target(dir)),
            0,
        );
        let user = self.table(USER);
        let rule = &user["env_proxy"][0];
        assert_eq!(rule["mappings"][0].as_str(), Some(ALIAS));
        assert_eq!(rule["source"].as_str(), Some(source));
        let manifest = self.table(MANIFEST);
        let entry = &manifest["entries"]["demo"];
        assert_eq!(entry["format"].as_str(), Some("bound-v1"));
        assert_eq!(
            Path::new(entry["target"].as_str().unwrap()),
            self.target(dir)
        );
        self.check_protocol("__launch");
        assert!(fs::read(self.0.join(PROJECT)).unwrap() == project);
        self.events("");
    }

    fn invoke(&self, cmd: &mut Command, outcome: Result<&str, &str>) {
        let before = self.installed();
        let (stdout, stderr) = self.run(cmd, i32::from(outcome.is_err()));
        assert!(stdout.is_empty());
        if let Err(reason) = outcome {
            assert!(stderr.contains(reason), "{stderr}");
        }
        self.events(outcome.unwrap_or(""));
        assert!(
            self.installed() == before,
            "execution changed installation evidence"
        );
    }

    fn legacy(&self, binary: &Path, dir: &str, project: bool, outcome: Result<&str, &str>) {
        self.invoke(
            self.cli(binary, project)
                .args(["env", "proxy", "exec", "--target"])
                .arg(self.target(dir))
                .arg("demo"),
            outcome,
        );
    }

    fn bound(&self, project: bool, outcome: Result<&str, &str>) {
        self.invoke(
            self.cli(Path::new(CURRENT), project)
                .arg("--config-dir")
                .arg(self.0.join("runtime"))
                .args(["env", "proxy", "__launch", "--", "demo"]),
            outcome,
        );
    }

    fn migrate(&self, convert: bool, preview: bool) -> String {
        let (files, mut user, project) = self.installed();
        let mut cmd = self.cli(Path::new(CURRENT), true);
        cmd.args(["state", "migrate"]);
        if convert {
            cmd.arg("--convert-project-disables");
        }
        if preview {
            cmd.arg("--dry-run");
        } else {
            user = super::fixture::migrated_config(&user);
        }
        let (out, _) = self.run(&mut cmd, 0);
        let (after, config, local) = self.installed();
        assert!(after == files && config == user);
        if preview || !convert {
            assert!(local == project);
        }
        self.events("");
        out
    }
}

#[test]
fn f17_installed_proxy_discards_pending_values_after_identical_rebind() {
    use std::time::{Duration, Instant};

    let case = Case::proxy();
    fs::copy(CURRENT, case.0.join(format!("tools/shine{EXE_SUFFIX}"))).unwrap();
    case.bind("A");
    let launch = || {
        let bin = case.0.join("runtime/bin");
        #[cfg(unix)]
        let mut cmd = case.cli(&bin.join("demo"), true);
        #[cfg(windows)]
        let mut cmd = {
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            let mut cmd = case.cli(&system.join("System32").join("cmd.exe"), true);
            cmd.args(["/d", "/v:off", "/c", "demo.cmd"]);
            cmd
        };
        cmd.env("SHINE_CONFIG_DIR", case.0.join("other")).env(
            "PATH",
            std::env::join_paths([bin, case.0.join("tools"), case.0.join("B")]).unwrap(),
        );
        cmd
    };
    let grant = || {
        case.table(USER)["env_proxy"][0]["grant_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = grant();
    let launchers = case.launchers();
    // Separate capture files so the concurrent installer cannot truncate this invocation's output.
    let pending = Case::new();
    pending.write("events", "");
    let (events, resume) = (pending.0.join("events"), pending.0.join("resume"));
    let mut cmd = launch();
    cmd.env("PROXY_TEST_EVENTS", &events)
        .env("PROXY_TEST_RESUME", &resume);
    std::thread::scope(|scope| {
        let child = scope.spawn(|| pending.run(&mut cmd, 1));
        let deadline = Instant::now() + Duration::from_secs(15);
        while fs::read(&events).unwrap().is_empty() {
            assert!(
                !child.is_finished() && Instant::now() < deadline,
                "backend did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        case.bind("A");
        assert_ne!(first, grant());
        assert!(launchers == case.launchers());
        let rebound = case.installed();
        fs::write(resume, "").unwrap();
        let (out, err) = child.join().unwrap();
        assert!(
            out.is_empty() && err.contains("configuration changed during proxy preparation"),
            "{err}"
        );
        assert_eq!(fs::read(events).unwrap(), b"gpg\n");
        assert!(rebound == case.installed());
    });
    case.invoke(&mut launch(), Ok("gpg\nA alias\n"));
    assert!(!case.0.join("other").exists());
}

#[test]
fn current_binding_reaches_synthetic_backend_and_target() {
    let case = Case::proxy();
    case.bind("A");
    case.bound(false, Ok("gpg\nA alias\n"));
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h01_enabled_install_requires_a_fresh_grant() {
    let (case, old) = Case::historical();
    case.install(old, "A", ALIAS, false);
    case.legacy(old, "A", false, Ok("gpg\nA alias\n"));
    case.legacy(Path::new(CURRENT), "A", false, Err(LEGACY));
    case.bind("A");
    case.bound(false, Ok("gpg\nA alias\n"));
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h02_disabled_user_install_preserves_pass_through() {
    let (case, old) = Case::historical();
    case.install(old, "A", ALIAS, false);
    case.run(
        case.cli(old, false)
            .args(["env", "proxy", "disable", "demo"]),
        0,
    );
    assert_eq!(
        case.table(USER)["env_proxy"][0]["enabled"].as_bool(),
        Some(false)
    );
    for binary in [old, Path::new(CURRENT)] {
        case.legacy(binary, "A", false, Ok("A pass\n"));
    }
    case.bind("A");
    case.bound(false, Ok("A pass\n"));
}

fn project_disable(mapping: &str, convertible: bool) {
    let (case, old) = Case::historical();
    case.install(old, "A", mapping, false);
    case.run(
        case.cli(old, true)
            .args(["env", "proxy", "disable", "demo", "--project"]),
        0,
    );
    let local = case.table(PROJECT);
    assert_eq!(local["env_proxy"][0]["enabled"].as_bool(), Some(false));
    assert_eq!(local["env_proxy"][0]["with"][0].as_str(), Some(mapping));
    case.legacy(
        old,
        "A",
        false,
        Ok(if convertible {
            "gpg\nA plain-name\n"
        } else {
            "gpg\nA alias\n"
        }),
    );
    case.legacy(old, "A", true, Ok("A pass\n"));
    case.legacy(Path::new(CURRENT), "A", true, Ok("A pass\n"));
    case.migrate(false, false);
    case.bind("A");
    case.bound(false, Ok("gpg\nA alias\n"));
    case.bound(true, Ok("A pass\n"));
    let before = case.installed();
    case.migrate(false, false);
    let reason = if convertible {
        "move the legacy disable"
    } else {
        "aliased or unsupported rules manually"
    };
    assert!(case.migrate(true, true).contains(reason));
    assert!(case.migrate(true, false).contains(reason));
    if convertible {
        let project = case.table(PROJECT);
        assert!(!project.contains_key("env_proxy"));
        assert_eq!(project["proxy"]["disable"][0].as_str(), Some("demo"));
        assert!(project["env"] == local["env"]);
    } else {
        assert!(case.installed() == before);
    }
    case.bound(true, Ok("A pass\n"));
    case.bound(false, Ok("gpg\nA alias\n"));
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h03_convert_plain_project_disable_after_rebinding() {
    project_disable("TOKEN", true);
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h04_retain_aliased_project_disable_after_rebinding() {
    project_disable(ALIAS, false);
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h05_project_reinstall_cannot_transfer_the_user_grant() {
    let (case, old) = Case::historical();
    case.install(old, "A", ALIAS, false);
    case.legacy(old, "A", false, Ok("gpg\nA alias\n"));
    let user = fs::read(case.0.join(USER)).unwrap();
    case.install(old, "B", "OTHER=VALUE", true);
    assert!(fs::read(case.0.join(USER)).unwrap() == user);
    case.legacy(old, "B", true, Ok("B project\n"));
    case.legacy(old, "B", false, Ok("gpg\nB alias\n"));
    case.legacy(Path::new(CURRENT), "B", true, Err(PROJECT_MAPPING));
    case.legacy(Path::new(CURRENT), "B", false, Err(LEGACY));
    case.bind("B");
    case.bound(false, Ok("gpg\nB alias\n"));
    case.bound(true, Err(PROJECT_MAPPING));
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h06_project_only_install_does_not_create_user_authority() {
    let (case, old) = Case::historical();
    case.install(old, "B", "OTHER=VALUE", true);
    case.legacy(old, "B", true, Ok("B project\n"));
    case.legacy(old, "B", false, Ok("B pass\n"));
    case.legacy(Path::new(CURRENT), "B", true, Err(PROJECT_MAPPING));
    case.legacy(Path::new(CURRENT), "B", false, Ok("B pass\n"));
    case.migrate(false, false);
    assert!(!case.table(USER).contains_key("env_proxy"));
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn h07_retired_overlay_never_falls_back_to_personal_values() {
    let (case, old) = Case::historical();
    for dir in ["personal", "company"] {
        fs::create_dir(case.0.join(dir)).unwrap();
    }
    case.write("personal/shine.env.toml", "TOKEN_SECRET='YQ=='\n");
    case.write("company/shine.env.toml", "TOKEN='PRIVATE_CANARY_COMPANY'\n");
    case.write(
        USER,
        "schema_version=2\npresets_overlay_dir='../personal'\n",
    );
    case.write(PROJECT, "presets_overlay_dir='../company'\n");
    case.install(old, "A", ALIAS, false);
    case.legacy(old, "A", true, Ok("A company\n"));
    case.legacy(old, "A", false, Ok("gpg\nA alias\n"));
    case.bind("A");
    case.bound(false, Ok("gpg\nA alias\n"));
    let blocked = Err("legacy project overlay may change the credential source");
    case.bound(true, blocked);
    case.write("company/shine.env.toml", "TOKEN='PRIVATE_CANARY_BROKEN\n");
    case.bound(true, blocked);
    fs::rename(case.0.join("company"), case.0.join("missing")).unwrap();
    case.bound(true, blocked);
    case.write("project/shine.env.toml", "TOKEN='PRIVATE_CANARY_PROJECT'\n");
    case.bound(true, Ok("A project\n"));
}
