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

const STAGES: [&str; 8] = [
    "entry", "invoke", "shim", "resolved", "start", "started", "exited", "return",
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
    let times = STAGES
        .map(|stage| format!("{stage}={:?}", checkpoint(&trace, stage)))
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
        "entry 123\ninvoke 456\nshim 457\nresolved 460\nstart 462\nstarted PRIVATE_CANARY\n",
    );
    case.write("events", "gpg\nA user\ngpg\nPRIVATE_CANARY\n");
    case.write("tmp/shine-gpg-secret-PRIVATE_CANARY", "PRIVATE_CANARY");
    case.write("stdout", "PRIVATE_CANARY");
    case.write("stderr", "");
    assert_eq!(
        timeout_summary(&case),
        "utc_ms(entry=Some(123), invoke=Some(456), shim=Some(457), resolved=Some(460), \
         start=Some(462), started=None, exited=None, return=None) gpg_temp_present=Some(true) \
         gpg=Some(2) target_a=Some(1) target_b=Some(0) stdout_bytes=Some(14) stderr_bytes=Some(0)"
    );
}

impl Shell {
    fn command(self, case: &Case, project: bool) -> Command {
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
                case.write("entry.ps1", r#"$ErrorActionPreference = 'Stop'
$traceFile = "$PSCommandPath.trace"
function Write-ShineTestStage($stage) {
    if ($env:PROXY_TEST_PS -eq '5') {
        [IO.File]::AppendAllText($traceFile, "$stage $([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())`n")
    }
}
Write-ShineTestStage entry
if ($PSVersionTable.PSVersion.Major -ne [int]$env:PROXY_TEST_PS) { exit 52 }
if ($env:PROXY_TEST_PS -eq '5' -and $PSVersionTable.PSVersion.Minor -ne 1) { exit 53 }
if ($env:PROXY_TEST_TRACE_SHIM) {
    # Observe the installed script in place. Its bytes are part of the grant.
    $points = @{
        '$shine = Get-Command shine.exe ' = { Write-ShineTestStage shim }
        '$argv = @(' = { Write-ShineTestStage resolved }
        '[void]$process.Start()' = { Write-ShineTestStage start }
        '$process.WaitForExit()' = { if ($process.Id -gt 0) { Write-ShineTestStage started } }
        '$code = $process.ExitCode' = { Write-ShineTestStage exited }
    }
    $lines = [IO.File]::ReadAllLines($env:PROXY_SHIM)
    foreach ($prefix in $points.Keys) {
        $line = for ($i = 0; $i -lt $lines.Length; $i++) {
            if ($lines[$i].TrimStart().StartsWith($prefix)) { $i + 1 }
        }
        if ($line -isnot [int]) { throw 'Missing or ambiguous proxy checkpoint' }
        $point = Set-PSBreakpoint -Script $env:PROXY_SHIM -Line $line -Action $points[$prefix]
        if (-not $point.Enabled) { throw 'Inactive proxy checkpoint' }
    }
}
Write-ShineTestStage invoke
if ($env:PROXY_TEST_LEGACY) {
    & $env:PROXY_SHIM 'first' '--target' '--config-dir' 'other' 'a b'
} else {
    & $env:PROXY_SHIM '--' '--target' '--config-dir' 'other' '' 'a b' 'quote"value' 'trailing\' 'slash\"quote'
}
Write-ShineTestStage return
exit $LASTEXITCODE
"#);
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
        let mut cmd = self.command(case, project);
        // Only the first, outside-project call of the current 5.1 exercise.
        let trace_shim = matches!(self, Self::PowerShell51) && !project;
        if trace_shim {
            cmd.env("PROXY_TEST_TRACE_SHIM", "1");
        }
        self.run_script(case, cmd, outcome);
        if trace_shim {
            let trace = fs::read_to_string(case.0.join("entry.ps1.trace")).unwrap();
            for stage in STAGES {
                assert!(
                    checkpoint(&trace, stage).is_some(),
                    "missing {stage} checkpoint"
                );
            }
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
        let case = Case::proxy_fixture(Case::named("shine 中文"));
        fs::copy(CURRENT, case.0.join("tools/shine.exe")).unwrap();
        fs::write(case.0.join("stdin"), INPUT).unwrap();
        case.write(USER, "schema_version=2\n[env]\nTOKEN_SECRET='YQ=='\nTOKEN='PRIVATE_CANARY_PLAIN'\nURL='user'\n");
        let extra = ["TOKEN=MIRROR", "URL=ENDPOINT"];
        case.bind_rule("A", "inherit", &extra);
        self.check(&case, false, Target("gpg\nA user\n"));
        self.check(&case, true, Target("gpg\nA user\n"));
        self.check(&case, true, BackendFailure);
        case.write(PROJECT, FULL);
        self.check(&case, true, Target("A project\n"));
        case.write(PROJECT, "[env]\nURL='project'\n");
        self.check(&case, true, Refusal("incomplete proxy values"));

        case.bind_rule("A", "project", &extra);
        case.write(PROJECT, "[env]\n");
        self.check(
            &case,
            true,
            Refusal("proxy requires all values in the project"),
        );
        case.write(PROJECT, FULL);
        self.check(&case, true, Target("A project\n"));

        case.bind_rule("A", "inherit", &extra);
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
