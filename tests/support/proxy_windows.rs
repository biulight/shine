//! Installed Windows script → selected CLI → native target.
use super::{CURRENT, Case, PROJECT, USER};
use std::{
    env, fs,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

#[path = "proxy_matrix.rs"]
mod matrix;

const INPUT: &[u8] = b"input\0\xfe\r\n";
const FULL: &str = "[env]\nTOKEN='PRIVATE_CANARY_PROJECT'\nURL='project'\n";

#[derive(Debug)]
enum Expected {
    Target(&'static str),
    Refusal(&'static str),
    UnknownEntry,
    BackendFailure,
}
use Expected::*;

#[derive(Clone, Copy, Debug)]
enum Shell {
    Cmd,
    CmdPage(u16),
    PowerShell51,
    Pwsh,
}

const SHIM_STAGES: [&str; 5] = ["shim", "resolved", "start", "started", "exited"];
const SELECT_STAGES: [&str; 2] = ["select", "selected"];

// Windows PowerShell can augment an inherited PSModulePath at startup.
// Pin it in the control script before its first Utility command instead.
const SYSTEM_MODULES: &str = r#"$env:PSModulePath = "$PSHOME\Modules"
if ($env:PSModulePath -ne "$PSHOME\Modules" -or ![IO.Directory]::Exists($env:PSModulePath)) { exit 55 }
Write-ShineTestStage system
"#;
const SELECT: &str = r#"Write-ShineTestStage select
$first = 1, 2 | Select-Object -First 1
Write-ShineTestStage selected
if ($first -isnot [int] -or $first -ne 1) { exit 54 }
"#;
// Observe the installed script in place. Its bytes are part of the grant.
const BREAKPOINTS: &str = r#"$points = [ordered]@{
    '$shine = Get-Command shine.exe ' = { Write-ShineTestStage shim }
    '$argv = @(' = { Write-ShineTestStage resolved }
    '[void]$process.Start()' = { Write-ShineTestStage start }
    '$process.WaitForExit()' = { if ($process.Id -gt 0) { Write-ShineTestStage started } }
    '$code = $process.ExitCode' = { Write-ShineTestStage exited }
}
Write-ShineTestStage read
$lines = [IO.File]::ReadAllLines($env:PROXY_SHIM)
Write-ShineTestStage read_ok
$n = 0
foreach ($prefix in $points.Keys) {
    $line = for ($i = 0; $i -lt $lines.Length; $i++) {
        if ($lines[$i].TrimStart().StartsWith($prefix)) { $i + 1 }
    }
    if ($line -isnot [int]) { throw 'Missing or ambiguous proxy checkpoint' }
    $n++
    Write-ShineTestStage "arm$n"
    $point = Set-PSBreakpoint -Script $env:PROXY_SHIM -Line $line -Action $points[$prefix]
    Write-ShineTestStage "armed$n"
    if (-not $point.Enabled) { throw 'Inactive proxy checkpoint' }
}
"#;
const ARM_STAGES: [&str; 12] = [
    "read", "read_ok", "arm1", "armed1", "arm2", "armed2", "arm3", "armed3", "arm4", "armed4",
    "arm5", "armed5",
];

fn checkpoint(trace: &str, stage: &str) -> Option<u64> {
    trace.lines().find_map(|line| {
        let (name, time) = line.split_once(' ')?;
        if name != stage {
            return None;
        }
        time.parse().ok()
    })
}

// Never echo arbitrary child output, arguments or event text on a timeout.
fn timeout_summary(case: &Case) -> String {
    let trace = fs::read_to_string(case.0.join("entry.ps1.trace")).unwrap_or_default();
    let times = ["entry"]
        .into_iter()
        .chain(
            ["system"]
                .into_iter()
                .chain(SELECT_STAGES)
                .chain(ARM_STAGES)
                .filter(|name| checkpoint(&trace, name).is_some()),
        )
        .chain(["invoke"])
        .chain(SHIM_STAGES)
        .chain(["return"])
        .map(|stage| format!("{stage}={:?}", checkpoint(&trace, stage)))
        .collect::<Vec<_>>()
        .join(", ");
    let events = fs::read_to_string(case.0.join("events"));
    let count = |name: &str| {
        events.as_ref().ok().map(|s| {
            s.lines()
                .filter(|l| l.split_whitespace().next() == Some(name))
                .count()
        })
    };
    let size = |name: &str| fs::metadata(case.0.join(name)).ok().map(|m| m.len());
    // A remaining ciphertext file can locate a stall before the GPG probe logs
    // its first event. Absence after cleanup does not rule out prior staging.
    let gpg_temp = fs::read_dir(case.0.join("tmp")).ok().and_then(|files| {
        for file in files {
            if file
                .ok()?
                .file_name()
                .to_string_lossy()
                .starts_with("shine-gpg-secret-")
            {
                return Some(true);
            }
        }
        Some(false)
    });
    format!(
        "utc_ms({times}) gpg_temp_present={gpg_temp:?} gpg={:?} target_a={:?} target_b={:?} stdout_bytes={:?} stderr_bytes={:?}",
        count("gpg"),
        count("A"),
        count("B"),
        size("stdout"),
        size("stderr"),
    )
}

#[test]
fn timeout_summary_reports_only_known_checkpoints_counts_and_lengths() {
    let case = Case::new();
    case.write(
        "entry.ps1.trace",
        "entry 123\nread 124\narm1 125\narmed1 PRIVATE_CANARY\nPRIVATE_CANARY 126\n\
         invoke 456\nshim 457\nresolved 460\nstart 462\nstarted PRIVATE_CANARY\n",
    );
    case.write("events", "gpg\nA user\ngpg\nPRIVATE_CANARY\n");
    case.write("tmp/shine-gpg-secret-PRIVATE_CANARY", "PRIVATE_CANARY");
    case.write("stdout", "PRIVATE_CANARY");
    case.write("stderr", "");
    assert_eq!(
        timeout_summary(&case),
        "utc_ms(entry=Some(123), read=Some(124), arm1=Some(125), invoke=Some(456), \
         shim=Some(457), resolved=Some(460), \
         start=Some(462), started=None, exited=None, return=None) gpg_temp_present=Some(true) \
         gpg=Some(2) target_a=Some(1) target_b=Some(0) stdout_bytes=Some(14) stderr_bytes=Some(0)"
    );
}

impl Shell {
    fn command(self, case: &Case, project: bool) -> Command {
        self.command_with_probe(case, project, "")
    }

    fn command_with_probe(self, case: &Case, project: bool, probe: &str) -> Command {
        let system = PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32");
        let cwd = case.0.join(if project { "project" } else { "outside" });
        let bin = case.0.join("runtime/bin");
        let mut cmd = match self {
            Self::Cmd | Self::CmdPage(_) => {
                let mut cmd = case.cli(&system.join("cmd.exe"), project);
                cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
                    .args(["/D", "/V:OFF", "/C"]);
                if let Self::CmdPage(page) = self {
                    // Do not let chcp consume the caller's input stream.
                    cmd.raw_arg(format!(
                        r#"@"%SystemRoot%\System32\chcp.com" {page} <nul >nul &&"#
                    ));
                }
                cmd.raw_arg(r#"DeMo.cmd -- --target --config-dir other "" "a b""#);
                cmd
            }
            Self::PowerShell51 | Self::Pwsh => {
                let (exe, major) = match self {
                    Self::PowerShell51 => {
                        (system.join("WindowsPowerShell/v1.0/powershell.exe"), "5")
                    }
                    _ => (
                        env::split_paths(&env::var_os("PATH").unwrap())
                            .filter(|dir| dir.is_absolute())
                            .map(|dir| dir.join("pwsh.exe"))
                            .find(|p| p.is_file())
                            .expect("PowerShell 7 on PATH"),
                        "7",
                    ),
                };
                case.write("entry.ps1", &[r#"$ErrorActionPreference = 'Stop'
$traceFile = "$PSCommandPath.trace"
function Write-ShineTestStage($stage) {
    if ($env:PROXY_TEST_PS -eq '5') {
        [IO.File]::AppendAllText($traceFile, "$stage $([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())`n")
    }
}
Write-ShineTestStage entry
if ($PSVersionTable.PSVersion.Major -ne [int]$env:PROXY_TEST_PS) { exit 52 }
if ($env:PROXY_TEST_PS -eq '5' -and $PSVersionTable.PSVersion.Minor -ne 1) { exit 53 }
"#, probe, r#"Write-ShineTestStage invoke
if ($env:PROXY_TEST_LEGACY) {
    & $env:PROXY_SHIM 'first' '--target' '--config-dir' 'other' 'a b'
} else {
    & $env:PROXY_SHIM '--' '--target' '--config-dir' 'other' '' 'a b' 'quote"value' 'trailing\' 'slash\"quote'
}
Write-ShineTestStage return
exit $LASTEXITCODE
"#].concat());
                let mut cmd = case.cli(&exe, project);
                cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
                    .arg(case.0.join("entry.ps1"))
                    .env("PROXY_TEST_PS", major)
                    .env("PROXY_SHIM", bin.join("DeMo.ps1"));
                cmd
            }
        };
        // PATH would select B if the CLI rediscovered the target instead of using the receipt.
        cmd.env(
            "PATH",
            env::join_paths([bin, case.0.join("tools"), case.0.join("B")]).unwrap(),
        )
        .env("PROXY_TEST_CWD", cwd)
        .env("SHINE_CONFIG_DIR", case.0.join("other"))
        .env("VALUE", "parent")
        .env("MIRROR", "original")
        .env("ENDPOINT", "parent");
        cmd
    }

    fn check(self, case: &Case, project: bool, outcome: Expected) {
        let before = case.installed();
        self.execute(case, project, outcome);
        assert!(
            case.installed() == before,
            "execution changed installation evidence"
        );
    }

    fn execute(self, case: &Case, project: bool, outcome: Expected) {
        self.run_script(case, self.command(case, project), outcome);
        if matches!(self, Self::PowerShell51) && !project {
            assert_trace(case, false, &[], &[]);
        }
    }

    fn run_script(self, case: &Case, mut cmd: Command, outcome: Expected) {
        eprintln!("{self:?} expected {outcome:?}");
        let (status, events, refusal) = match outcome {
            Target(events) => (37, events, None),
            Refusal(reason) => (1, "", Some(reason)),
            UnknownEntry => (2, "", Some("unrecognized subcommand '__launch'")),
            BackendFailure => {
                cmd.env("PROXY_TEST_FAIL", "1");
                (1, "gpg\n", Some("gpg decrypt failed"))
            }
        };
        let stdin = fs::File::open(case.0.join("stdin")).unwrap();
        if matches!(self, Self::PowerShell51) {
            case.write("entry.ps1.trace", "");
        }
        let (out, err) = case.capture(&mut cmd, stdin.into(), status, |elapsed| {
            if matches!(self, Self::PowerShell51) {
                eprintln!(
                    "PowerShell51 timeout after {elapsed:?}: {}",
                    timeout_summary(case)
                );
            }
        });
        case.events(events);
        if let Some(reason) = refusal {
            assert!(out.is_empty());
            let diagnostic = String::from_utf8_lossy(&err);
            assert!(diagnostic.contains(reason), "{diagnostic}");
        } else {
            assert_eq!(out, INPUT);
            assert_eq!(err, b"probe\0\xff\n");
        }
        assert!(!case.0.join("other").exists());
        assert!(!case.0.join("home/.shine").exists());
    }

    fn exercise(self) {
        let case = current_case();
        self.check(&case, false, Target("gpg\nA user\n"));
        self.check(&case, true, Target("gpg\nA user\n"));
        self.check(&case, true, BackendFailure);
        case.write(PROJECT, FULL);
        self.check(&case, true, Target("A project\n"));
        case.write(PROJECT, "[env]\nURL='project'\n");
        self.check(&case, true, Refusal("incomplete proxy values"));

        case.bind_rule("A", "project", &EXTRA);
        case.write(PROJECT, "[env]\n");
        self.check(
            &case,
            true,
            Refusal("proxy requires all values in the project"),
        );
        case.write(PROJECT, FULL);
        self.check(&case, true, Target("A project\n"));

        case.bind_rule("A", "inherit", &EXTRA);
        case.write(PROJECT, "[proxy]\ndisable=['DEMO']\n");
        self.check(&case, true, Target("A pass\n"));
        case.write(PROJECT, "[env]\n");
        self.check(&case, true, Target("gpg\nA user\n"));
        case.run(
            case.cli(Path::new(CURRENT), false)
                .args(["env", "proxy", "disable", "demo"]),
            0,
        );
        case.events("");
        self.check(&case, true, Target("A pass\n"));
        // Deny access to a sibling the calling shell itself never opens.
        let sibling = case.0.join("runtime/bin/demo");
        let saved = case.0.join("saved");
        let before = case.installed();
        fs::rename(&sibling, &saved).unwrap();
        self.execute(&case, true, Refusal("proxy launcher set is incomplete"));
        assert!(!sibling.exists());
        fs::rename(&saved, &sibling).unwrap();
        assert!(case.installed() == before);
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&sibling)
            .unwrap();
        // ERROR_SHARING_VIOLATION is independent of the system UI language.
        self.execute(&case, true, Refusal("os error 32"));
        drop(held);
        assert!(case.installed() == before);
        self.check(&case, true, Target("A pass\n"));
    }
}

const EXTRA: [&str; 2] = ["TOKEN=MIRROR", "URL=ENDPOINT"];

fn current_case() -> Case {
    let case = Case::proxy_fixture(Case::named("shine 中文"));
    fs::copy(CURRENT, case.0.join("tools/shine.exe")).unwrap();
    fs::write(case.0.join("stdin"), INPUT).unwrap();
    case.write(
        USER,
        "schema_version=2\n[env]\nTOKEN_SECRET='YQ=='\nTOKEN='PRIVATE_CANARY_PLAIN'\nURL='user'\n",
    );
    case.bind_rule("A", "inherit", &EXTRA);
    case
}

enum Probe {
    Cold,
    Select,
    Breakpoints,
}

// Each control gets a separate installation, home and powershell.exe.
fn powershell_control(probe: Probe, system_modules: bool) {
    let case = current_case();
    let before = case.installed();
    let (code, setup, shim): (&str, &[&str], &[&str]) = match probe {
        Probe::Cold => ("", &[], &[]),
        Probe::Select => (SELECT, &SELECT_STAGES, &[]),
        Probe::Breakpoints => (BREAKPOINTS, &ARM_STAGES, &SHIM_STAGES),
    };
    let path = if system_modules { SYSTEM_MODULES } else { "" };
    let shell = Shell::PowerShell51;
    let cmd = shell.command_with_probe(&case, false, &[path, code].concat());
    shell.run_script(&case, cmd, Target("gpg\nA user\n"));
    assert!(case.installed() == before);
    assert_trace(&case, system_modules, setup, shim);
}

fn assert_trace(case: &Case, system_modules: bool, setup: &[&str], shim: &[&str]) {
    let trace = fs::read_to_string(case.0.join("entry.ps1.trace")).unwrap();
    let mut lines = trace.lines();
    for stage in ["entry"]
        .into_iter()
        .chain(system_modules.then_some("system"))
        .chain(setup.iter().copied())
        .chain(["invoke"])
        .chain(shim.iter().copied())
        .chain(["return"])
    {
        assert!(
            checkpoint(lines.next().unwrap_or_default(), stage).is_some(),
            "missing or out-of-order {stage} checkpoint"
        );
    }
    assert!(lines.next().is_none());
}

#[test]
fn powershell51_cold_system_modules() {
    powershell_control(Probe::Cold, true);
}

#[test]
fn powershell51_select_default() {
    powershell_control(Probe::Select, false);
}

#[test]
fn powershell51_select_system_modules() {
    powershell_control(Probe::Select, true);
}

#[test]
fn powershell51_breakpoints_default() {
    powershell_control(Probe::Breakpoints, false);
}

#[test]
fn powershell51_breakpoints_system_modules() {
    powershell_control(Probe::Breakpoints, true);
}

#[test]
fn current_cmd() {
    Shell::Cmd.exercise();
}

#[test]
fn current_windows_powershell() {
    Shell::PowerShell51.exercise();
}

#[test]
fn current_pwsh() {
    Shell::Pwsh.exercise();
}
