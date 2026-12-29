//! Standalone Windows self-uninstall fixture. Only the read-only task query is valid.
use std::{env, fs, process::ExitCode};

fn main() -> ExitCode {
    let query = r#"$ErrorActionPreference = 'Stop'; $task = Get-ScheduledTask -TaskPath '\' | Where-Object { $_.TaskName -ceq 'Shine HTTP Server' }; if ($null -eq $task) { 'absent' } else { 'present' }"#;
    assert!(env::args().skip(1).eq([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        query
    ]));
    fs::write(env::var_os("SHINE_TEST_SERVICE_QUERY").unwrap(), []).unwrap();
    println!("absent");
    // A failing query must still block cleanup, even with plausible stdout.
    if env::var_os("SHINE_TEST_SERVICE_ERROR").is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
