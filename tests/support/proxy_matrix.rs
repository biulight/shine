//! Real paired installations at one absolute path. Swap one dimension at a time.
use super::super::{ALIAS, LEGACY, MANIFEST, PROJECT_MAPPING};
use super::{CURRENT, Case, Expected, Expected::*, FULL, INPUT, PROJECT, Shell, USER};
use std::{fs, path::Path};

const FILES: [&str; 3] = [
    "runtime/bin/demo",
    "runtime/bin/demo.cmd",
    "runtime/bin/demo.ps1",
];
const INVALID: &str = "proxy authorization is missing or inconsistent";
const PARSE: &str = "Failed to parse global config file";
const PASS: Expected = Target("A pass\n");
const USER_VALUE: Expected = Target("gpg\nA user\n");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Outside,
    Inside,
    Strict,
    UserOff,
    ProjectOff,
    OldOff,
    OldMap,
    Mismatch,
    DisabledMismatch,
    Mixed,
}
use Scenario::*;

const SCENARIOS: [Scenario; 10] = [
    Outside,
    Inside,
    Strict,
    UserOff,
    ProjectOff,
    OldOff,
    OldMap,
    Mismatch,
    DisabledMismatch,
    Mixed,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    Old,
    Current,
}
use Version::*;

fn expected(cli: Version, script: Version, rule: Version, scenario: Scenario) -> Expected {
    match (cli, script, rule, scenario) {
        // Historical behavior only. The old CLI trusts the script target even
        // with a different receipt, and ignores the new project disable list.
        (Old, Old, Old, UserOff | OldOff | DisabledMismatch) => PASS,
        (Old, Old, Old, OldMap) => Target("A legacy\n"),
        (Old, Old, Old, _) => USER_VALUE,
        (Old, Old, Current, _) => Refusal(PARSE),
        (Old, Current, _, _) => UnknownEntry,

        (Current, _, Old, Strict) => Refusal(PARSE),
        (Current, _, _, Mixed) | (Current, _, Current, Mismatch | DisabledMismatch) => {
            Refusal(INVALID)
        }
        (Current, Old, Current, _) => Refusal("cannot use the legacy --target entry point"),
        (Current, Current, Old, _) => Refusal("__launch requires a bound authorization"),
        (Current, Old, Old, Mismatch | DisabledMismatch) => {
            Refusal("proxy target does not match a unique installed target")
        }
        (Current, _, _, OldMap) => Refusal(PROJECT_MAPPING),
        (Current, _, _, UserOff | ProjectOff | OldOff) => PASS,
        (Current, Old, Old, _) => Refusal(LEGACY),
        (Current, Current, Current, Strict) => Refusal("requires all values in the project"),
        (Current, Current, Current, Inside) => Target("A project\n"),
        (Current, Current, Current, Outside) => USER_VALUE,
    }
}

struct Installation {
    launchers: Vec<Vec<u8>>,
    user: String,
    receipt: String,
}

impl Installation {
    fn read(case: &Case) -> Self {
        Self {
            launchers: case.launchers(),
            user: fs::read_to_string(case.0.join(USER)).unwrap(),
            receipt: fs::read_to_string(case.0.join(MANIFEST)).unwrap(),
        }
    }

    fn scripts(&self, case: &Case) {
        assert_eq!(self.launchers.len(), FILES.len());
        for (file, bytes) in FILES.iter().zip(&self.launchers) {
            fs::write(case.0.join(file), bytes).unwrap();
        }
    }

    fn restore(&self, case: &Case) {
        self.scripts(case);
        case.write(USER, &self.user);
        case.write(MANIFEST, &self.receipt);
    }
}

impl Case {
    fn select_cli(&self, binary: &Path) {
        let path = self.0.join("tools/shine.exe");
        fs::copy(binary, &path).unwrap();
        assert!(fs::read(binary).unwrap() == fs::read(path).unwrap());
        fs::write(self.0.join("stdin"), INPUT).unwrap();
    }

    fn launch(&self, shell: Shell, script: Version, project: bool, outcome: Expected) {
        let before = self.installed();
        let mut cmd = shell.command(self, project);
        cmd.env("PROXY_TEST_SINGLE", "1");
        if script == Old {
            cmd.env("PROXY_TEST_LEGACY", "1");
        }
        shell.run_script(self, cmd, outcome);
        assert!(
            self.installed() == before,
            "execution changed installation evidence"
        );
    }
}

struct Samples {
    legacy: Installation,
    bound: Installation,
    strict: Installation,
    old_off: String,
    old_map: String,
}

impl Samples {
    fn install(case: &Case, old: &Path) -> Self {
        case.install(old, "A", ALIAS, false);
        let legacy = Installation::read(case);
        case.run(
            case.cli(old, true)
                .args(["env", "proxy", "disable", "demo", "--project"]),
            0,
        );
        let old_off = fs::read_to_string(case.0.join(PROJECT)).unwrap();
        case.write(PROJECT, "[env]\nOTHER='PRIVATE_CANARY_LEGACY'\n");
        case.install(old, "A", "OTHER=VALUE", true);
        let old_map = fs::read_to_string(case.0.join(PROJECT)).unwrap();
        case.write(PROJECT, "[env]\n");
        legacy.restore(case);
        case.bind("A");
        let bound = Installation::read(case);
        case.bind_rule("A", "project", &[]);
        let strict = Installation::read(case);
        assert!(strict.launchers == bound.launchers);

        Self {
            legacy,
            bound,
            strict,
            old_off,
            old_map,
        }
    }

    fn image(&self, version: Version) -> &Installation {
        match version {
            Old => &self.legacy,
            Current => &self.bound,
        }
    }

    fn arrange(&self, case: &Case, rule: Version, scenario: Scenario) {
        let pair = if rule == Current && scenario == Strict {
            &self.strict
        } else {
            self.image(rule)
        };
        case.write(USER, &pair.user);
        case.write(MANIFEST, &pair.receipt);
        case.write(
            PROJECT,
            match scenario {
                Inside => FULL,
                ProjectOff => "[proxy]\ndisable=['demo']\n",
                OldOff => &self.old_off,
                OldMap => &self.old_map,
                _ => "[env]\n",
            },
        );

        // Only the legacy strict case adds an unrecognized field. Current
        // strict policy must have the real matching grant from installation.
        if (scenario == Strict && rule == Old) || matches!(scenario, UserOff | DisabledMismatch) {
            let mut user = case.table(USER);
            let mapping = user["env_proxy"][0].as_table_mut().unwrap();
            if scenario == Strict {
                mapping.insert("source".into(), "project".into());
            } else {
                mapping.insert("enabled".into(), false.into());
            }
            case.write(USER, &user.to_string());
        }
        if scenario == Mixed {
            let opposite = if rule == Old {
                &self.bound
            } else {
                &self.legacy
            };
            case.write(MANIFEST, &opposite.receipt);
        }
        if matches!(scenario, Mismatch | DisabledMismatch) {
            let mut receipt = case.table(MANIFEST);
            let entry = &mut receipt["entries"]["demo"];
            let other = toml::Value::try_from(case.target("B")).unwrap();
            if rule == Old {
                *entry = other;
            } else {
                entry["target"] = other;
            }
            case.write(MANIFEST, &receipt.to_string());
        }
    }
}

fn matrix(shell: Shell) {
    let (case, old) = ascii_installation();
    let samples = Samples::install(&case, old);
    let mut count = 0;
    for (cli, binary) in [(Old, old), (Current, Path::new(CURRENT))] {
        case.select_cli(binary);
        for script in [Old, Current] {
            samples.image(script).scripts(&case);
            for rule in [Old, Current] {
                for scenario in SCENARIOS {
                    samples.arrange(&case, rule, scenario);
                    let inside = !matches!(scenario, Outside | UserOff | Mismatch);
                    let outcome = expected(cli, script, rule, scenario);
                    eprintln!(
                        "{shell:?} cli={cli:?} launcher={script:?} rule={rule:?} {scenario:?} {outcome:?}"
                    );
                    case.launch(shell, script, inside, outcome);
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 80);
}

fn ascii_installation() -> (Case, &'static Path) {
    let (case, old) = Case::historical();
    assert!(
        case.0.to_str().unwrap().is_ascii(),
        "choose an ASCII temp directory for 2.14.2 launchers"
    );

    (case, old)
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn matrix_cmd() {
    matrix(Shell::Cmd)
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn matrix_powershell51() {
    matrix(Shell::PowerShell51)
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn matrix_pwsh() {
    matrix(Shell::Pwsh)
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn legacy_unicode_target() {
    let (case, old) = ascii_installation();
    // Only the target leaf is non-ASCII. A lossy decode cannot select a
    // different runtime or escape the fixture.
    fs::create_dir(case.0.join("中文")).unwrap();
    fs::copy(case.target("A"), case.target("中文")).unwrap();
    case.install(old, "中文", ALIAS, false);
    case.select_cli(old);
    const FOUND: Expected = Target("gpg\n中文 user\n");
    const LOST: Expected = Refusal("no longer exists");
    case.launch(Shell::CmdPage(437), Old, false, LOST);
    case.launch(Shell::CmdPage(65001), Old, false, FOUND);
    let ps = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let (page, _) = case.run(
        case.command(&ps, false).args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Text.Encoding]::Default.CodePage",
        ]),
        0,
    );
    let page: u16 = page.trim().parse().unwrap();
    eprintln!("Windows PowerShell default code page {page}");
    case.launch(
        Shell::PowerShell51,
        Old,
        false,
        if page == 65001 { FOUND } else { LOST },
    );
    case.launch(Shell::Pwsh, Old, false, FOUND);

    case.select_cli(Path::new(CURRENT));
    case.bind("中文");
    for shell in [Shell::CmdPage(437), Shell::PowerShell51, Shell::Pwsh] {
        case.launch(shell, Current, false, FOUND);
    }
}

#[test]
#[ignore = "requires trusted SHINE_TEST_V2142"]
fn interrupted_template_migration() {
    let (case, old) = ascii_installation();
    case.install(old, "A", ALIAS, false);
    let prior = Installation::read(&case);
    case.bind("A");
    let bound = Installation::read(&case);
    case.select_cli(Path::new(CURRENT));

    // Reconstruct the publication boundary after the first two replacements.
    // Without a migration record the remaining 2.x PowerShell member is foreign.
    fs::write(case.0.join(FILES[2]), &prior.launchers[2]).unwrap();
    case.launch(
        Shell::Cmd,
        Current,
        false,
        Refusal("proxy launcher set is incomplete"),
    );
    let before = case.installed();
    let (_, err) = case.run(
        case.cli(Path::new(CURRENT), false)
            .args(["env", "proxy", "uninstall", "demo"]),
        1,
    );
    assert!(err.contains("bound proxy launcher conflict"), "{err}");
    case.events("");
    assert!(case.installed() == before);

    let runtime = toml::Value::try_from(case.0.join("runtime")).unwrap();
    let target = toml::Value::try_from(case.target("A")).unwrap();
    case.write(MANIFEST, &format!(
        "{}\n[entries.demo.migration]\nruntime={runtime}\ntarget={target}\nformat='bound'\npresent=[true,true,true]\n",
        bound.receipt
    ));
    case.launch(Shell::Cmd, Current, false, Refusal(INVALID));
    case.launch(Shell::PowerShell51, Old, false, Refusal(INVALID));
    case.bind("A");
    assert!(
        !case.table(MANIFEST)["entries"]["demo"]
            .as_table()
            .unwrap()
            .contains_key("migration")
    );
    assert!(case.launchers() == bound.launchers);
    case.launch(Shell::PowerShell51, Current, false, USER_VALUE);
    case.launch(Shell::Cmd, Current, false, USER_VALUE);
}

#[test]
fn companion_integrity_and_case_conflicts() {
    let case = Case::proxy();
    case.select_cli(Path::new(CURRENT));
    case.bind("A");
    let before = case.installed();
    for (index, path) in FILES.into_iter().enumerate() {
        // Execute a different member so that the CLI, not the calling shell,
        // diagnoses the missing or edited file.
        let shell = if index == 1 { Shell::Pwsh } else { Shell::Cmd };
        let path = case.0.join(path);
        let saved = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        const INCOMPLETE: Expected = Refusal("proxy launcher set is incomplete");
        shell.run_script(&case, shell.command(&case, false), INCOMPLETE);
        assert!(!path.exists());
        fs::write(&path, [&saved[..], b"extra"].concat()).unwrap();
        case.launch(shell, Current, false, INCOMPLETE);
        fs::write(&path, saved).unwrap();
        assert!(case.installed() == before);
        case.launch(shell, Current, false, USER_VALUE);
    }
    case.write(PROJECT, "[proxy]\ndisable=['demo','DEMO']\n");
    case.launch(
        Shell::Cmd,
        Current,
        true,
        Refusal("ambiguous project proxy restrictions"),
    );
    case.write(PROJECT, "[proxy]\ndisable=['DEMO']\n");
    case.launch(Shell::Cmd, Current, true, PASS);
}

#[test]
fn moved_runtime_does_not_redirect_grant() {
    let case = Case::proxy();
    case.select_cli(Path::new(CURRENT));
    case.bind("A");
    let before = case.installed();
    let original = case.0.join("runtime");
    let moved = case.0.join("moved");
    fs::rename(&original, &moved).unwrap();
    fs::create_dir(&original).unwrap();
    fs::copy(
        moved.join("update-check.json"),
        original.join("update-check.json"),
    )
    .unwrap();
    // Execute the moved script with the caller also pointing to the moved
    // runtime. Its embedded absolute path still selects the empty original.
    for shell in [Shell::Cmd, Shell::Pwsh] {
        let mut cmd = shell.command(&case, false);
        cmd.env("SHINE_CONFIG_DIR", &moved)
            .env("PROXY_SHIM", moved.join("bin/demo.ps1"))
            .env(
                "PATH",
                std::env::join_paths([moved.join("bin"), case.0.join("tools")]).unwrap(),
            );
        shell.run_script(
            &case,
            cmd,
            Refusal("__launch requires a bound authorization"),
        );
        for file in FILES.into_iter().chain([USER, MANIFEST]) {
            assert!(!case.0.join(file).exists());
        }
    }
    fs::rename(&original, case.0.join("empty")).unwrap();
    fs::rename(&moved, &original).unwrap();
    assert!(case.installed() == before);
    case.launch(Shell::Cmd, Current, false, USER_VALUE);
    case.launch(Shell::Pwsh, Current, false, USER_VALUE);
}
