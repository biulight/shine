//! Reconstruct a complete launcher set from the previous receipt before any mutation.

use super::{FileSnapshot, MARKER, OutputPath, absolute_path, shell_quote};
use crate::env::workspace::file_groups::platform;
use anyhow::{Context, Result, ensure};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Format {
    Bound,
    Legacy,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Migration {
    runtime: std::path::PathBuf,
    target: std::path::PathBuf,
    format: Format,
    present: Vec<bool>,
}

fn names(command: &str, windows: bool) -> Vec<String> {
    let mut names = vec![command.to_owned()];
    if windows {
        names.extend([format!("{command}.cmd"), format!("{command}.ps1")]);
    }
    names
}

pub(super) fn check_windows_name(command: &str) -> Result<()> {
    ensure!(!command.ends_with('.'), "ambiguous Windows proxy command");
    Ok(())
}

// Older Windows records can themselves have a .cmd or .ps1 suffix.
pub(super) fn check_names<'a>(
    command: &str,
    recorded: impl Iterator<Item = &'a String>,
) -> Result<()> {
    check_windows_name(command)?;
    let requested = names(command, true);
    for other in recorded.filter(|name| name.as_str() != command) {
        ensure!(
            !names(other, true).iter().any(|name| requested
                .iter()
                .any(|path| path.eq_ignore_ascii_case(name.trim_end_matches('.')))),
            "proxy manifest contains a conflicting Windows launcher name"
        );
    }
    Ok(())
}

pub(super) fn paths(command: &str, state: &Path, windows: bool) -> Result<Vec<OutputPath>> {
    // Resolve aliases of the selected runtime, keeping bin itself as the final component.
    // Two installations can have byte-identical legacy launchers.
    let bin = OutputPath::new(state, &state.join("bin"))?;
    let exists = match std::fs::symlink_metadata(&bin.resolved) {
        Ok(meta) => {
            ensure!(
                meta.is_dir() && !platform::is_link(&meta),
                "proxy bin must be a directory inside the selected runtime without links or junctions"
            );
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    // Canonicalizing the launcher parent can restore the on-disk spelling (e.g. Bin).
    // Only accept a different spelling if both directories match without following links.
    let identity = |dir: &Path| platform::directory_identity(&platform::open_directory(dir)?);
    names(command, windows)
        .into_iter()
        .map(|name| {
            let path = OutputPath::new(state, &bin.declared().join(name))?;
            let parent = path
                .resolved
                .parent()
                .context("proxy launcher has no parent")?;
            ensure!(
                parent == bin.resolved || (exists && identity(&bin.resolved)? == identity(parent)?),
                "proxy bin destination changed; retry the command"
            );
            Ok(path)
        })
        .collect()
}

fn render(
    state: &Path,
    command: &str,
    target: &Path,
    windows: bool,
    format: Format,
) -> Result<Vec<Vec<u8>>> {
    let root = absolute_path(state.to_owned())?;
    let root = root
        .to_str()
        .context("proxy configuration path is not valid UTF-8")?;
    let target = target
        .to_str()
        .context("proxy target path is not valid UTF-8")?;
    let bound = format == Format::Bound;
    let option = |quoted: String| {
        if bound {
            format!(" --config-dir {quoted}")
        } else {
            String::new()
        }
    };
    let config = option(shell_quote::single_quote(root));
    let target_q = shell_quote::single_quote(target);
    let command_q = shell_quote::single_quote(command);
    let mut files = vec![format!("#!/bin/sh\n# {MARKER}\nexec shine{config} env proxy exec --target {target_q} {command_q} \"$@\"\n").into_bytes()];
    if windows {
        let config_cmd = option(format!("\"{}\"", root.replace('%', "%%")));
        // The pre-config-dir CMD template wrote literal percent signs.
        let target_cmd = if bound {
            target.replace('%', "%%")
        } else {
            target.to_owned()
        };
        let config_ps = option(format!("'{}'", root.replace('\'', "''")));
        let target_ps = target.replace('\'', "''");
        files.push(format!("@echo off\r\nREM {MARKER}\r\nshine{config_cmd} env proxy exec --target \"{target_cmd}\" {command} %*\r\n").into_bytes());
        files.push(format!("# {MARKER}\n& shine{config_ps} env proxy exec --target '{target_ps}' {command} @args\nexit $LASTEXITCODE\n").into_bytes());
    }
    Ok(files)
}

#[cfg(test)]
pub(super) fn prepare_shims(
    command: &str,
    target: &Path,
    state: &Path,
    windows: bool,
) -> Result<Vec<Vec<u8>>> {
    render(state, command, target, windows, Format::Bound)
}

/// The joint grant names the executable. Its launcher only selects the
/// installation and the command, so target arguments cannot select either.
pub(super) fn grant_shims(state: &Path, command: &str, windows: bool) -> Result<Vec<Vec<u8>>> {
    super::validate_install_command(command, windows)?;
    let root = state
        .to_str()
        .context("proxy configuration path is not valid UTF-8")?;
    ensure!(
        state.is_absolute(),
        "proxy installation path must be absolute"
    );
    let sh = shell_quote::single_quote(root);
    let mut files = vec![format!(
        "#!/bin/sh\n# {MARKER}\nexec shine --config-dir {sh} env proxy __launch -- '{command}' \"$@\"\n"
    ).into_bytes()];
    if windows {
        ensure!(
            !root.contains(['"', '\r', '\n']),
            "invalid Windows proxy installation path"
        );
        use base64::{Engine, engine::general_purpose::STANDARD};
        // Keep batch literals ASCII regardless of the active console code page.
        // Resolve only on PATH. The inner scope restores the scratch variable
        // before launch while the outer scope keeps delayed expansion disabled.
        // Leave the process last. A bare exit /b loses its status under cmd /C.
        let encoded = STANDARD.encode(root);
        files.push(
            format!(
                "@echo off\r\nREM {MARKER}\r\nsetlocal EnableExtensions DisableDelayedExpansion\r\n\
                 setlocal\r\nfor %%I in (shine.exe) do set \"_shine_proxy_exe=%%~$PATH:I\"\r\n\
                 if not defined _shine_proxy_exe exit /b 127\r\n\
                 endlocal & \"%_shine_proxy_exe%\" env proxy __launch --config-dir-base64 \"{encoded}\" -- {command} %*\r\n"
            )
            .into_bytes(),
        );
        let argv = format!(
            "'env', 'proxy', '__launch', '--config-dir-base64', '{encoded}', '--', '{command}'"
        );
        let body = shine_core::shell_quote::powershell_application_body("shine.exe", &argv);
        files.push(format!("\u{feff}# {MARKER}\n{body}").into_bytes());
    }
    Ok(files)
}

fn matches(snapshots: &[Option<FileSnapshot>], expected: &[Vec<u8>]) -> bool {
    expected.len() == snapshots.len()
        && snapshots
            .iter()
            .zip(expected)
            .enumerate()
            .all(|(index, (snapshot, bytes))| {
                snapshot.as_ref().is_none_or(|file| {
                    file.bytes == *bytes
                        && (index != 0 || file.mode.is_none_or(|mode| mode == 0o755))
                })
            })
}

pub(super) fn verify_grant(
    state: &Path,
    command: &str,
    windows: bool,
    snapshots: &[Option<FileSnapshot>],
) -> Result<()> {
    ensure!(
        snapshots.iter().all(Option::is_some)
            && matches(snapshots, &grant_shims(state, command, windows)?),
        "proxy launcher set is incomplete or does not match the bound authorization"
    );
    Ok(())
}

/// Only explicit management can accept holes or a recorded template transition.
pub(super) fn verify_edit(
    state: &Path,
    command: &str,
    receipt: Option<&super::Receipt>,
    windows: bool,
    snapshots: &[Option<FileSnapshot>],
) -> Result<Option<Migration>> {
    use super::Receipt;
    let Some(Receipt::Bound { migration, .. }) = receipt else {
        let target = match receipt {
            Some(Receipt::Legacy(path)) => Some(path.as_path()),
            _ => None,
        };
        return Ok(
            verify(state, command, target, windows, snapshots)?.map(|format| Migration {
                runtime: state.into(),
                target: target.expect("verified legacy target").into(),
                format,
                present: snapshots.iter().map(Option::is_some).collect(),
            }),
        );
    };
    let mut expected = grant_shims(state, command, windows)?;
    if let Some(old) = migration {
        ensure!(
            old.runtime.as_os_str() == state.as_os_str()
                && old.target.is_absolute()
                && old.present.len() == snapshots.len()
                && old.present.contains(&true),
            "invalid bound proxy migration record"
        );
        let legacy = render(state, command, &old.target, windows, old.format)?;
        for (i, file) in snapshots.iter().enumerate() {
            if old.present[i] && file.as_ref().is_some_and(|f| f.bytes == legacy[i]) {
                expected[i].clone_from(&legacy[i]);
            }
        }
    }
    ensure!(
        matches(snapshots, &expected),
        "bound proxy launcher conflict. Preserving all launchers for {command}"
    );
    Ok(migration.clone())
}

pub(super) fn verify(
    state: &Path,
    command: &str,
    recorded: Option<&Path>,
    windows: bool,
    snapshots: &[Option<FileSnapshot>],
) -> Result<Option<Format>> {
    if snapshots.iter().all(Option::is_none) {
        return Ok(None);
    }
    let target = recorded.with_context(|| {
        format!("no installation record for proxy {command}. Preserving existing launchers")
    })?;
    for format in [Format::Bound, Format::Legacy] {
        let expected = render(state, command, target, windows, format)?;
        if matches(snapshots, &expected) {
            return Ok(Some(format));
        }
    }
    anyhow::bail!(
        "proxy launcher was edited or conflicts with its receipt. Preserving all launchers for {command}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn f12_proxy_windows_shells_deliver_the_bound_argv_and_exit_status() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::{
            fs,
            io::Write,
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };

        fn check_missing(cmd: &mut Command, label: &str) -> std::io::Result<()> {
            let out = cmd.output()?;
            assert_eq!(out.status.code(), Some(127), "{label}: {out:?}");
            assert!(
                out.stdout.is_empty() && out.stderr.is_empty(),
                "{label}: {out:?}"
            );
            Ok(())
        }

        fn check_streams(cmd: &mut Command, label: &str) {
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let sent = child.stdin.take().unwrap().write_all(b"input\0\r\n");
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(37), "{label}: {out:?}");
            sent.unwrap();
            assert_eq!(out.stdout, b"output=input\0\r\n", "{label}: {out:?}");
            assert_eq!(out.stderr, b"probe stderr\n", "{label}: {out:?}");
        }

        let root = crate::test_support::make_temp_dir("shine-proxy-probe").await;
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let state = root.join("O'Connor %PATH%! 中文");
        let encoded = STANDARD.encode(state.to_str().unwrap());
        let probe = root.join("probe.rs");
        fs::write(
            &probe,
            r#"
            use std::{env,fs};
            use std::io::{Read, Write};
            fn main() {
                let config = env::var("PROBE_CONFIG").unwrap();
                let project = env::var("PROBE_PROJECT").unwrap();
                let project = fs::canonicalize(project).unwrap();
                assert_eq!(fs::canonicalize(".").unwrap(), project);
                if fs::canonicalize(env::current_exe().unwrap()).unwrap().parent() == Some(project.as_path()) {
                    std::process::exit(91);
                }
                let mut expected = vec!["env","proxy","__launch","--config-dir-base64",&config,"--","demo",
                    "--","--target","--config-dir","other","", "a b"];
                if env::var_os("PROBE_PS").is_some() {
                    expected.extend(["quote\"value", "trailing\\", "slash\\\"quote", "slash\\\n", "line\n"]);
                }
                assert_eq!(env::args().skip(1).collect::<Vec<_>>(),expected);
                let mut output = b"output=".to_vec();
                std::io::stdin().read_to_end(&mut output).unwrap();
                std::io::stdout().write_all(&output).unwrap();
                std::io::stderr().write_all(b"probe stderr\n").unwrap();
                std::process::exit(37);
            }
        "#,
        )
        .unwrap();
        let result = Command::new("rustc")
            .arg(&probe)
            .arg("-o")
            .arg(root.join("shine.exe"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        fs::copy(root.join("shine.exe"), project.join("shine.exe")).unwrap();
        let shims = grant_shims(&state, "demo", true).unwrap();
        fs::write(project.join("demo.cmd"), &shims[1]).unwrap();
        fs::write(project.join("demo.ps1"), &shims[2]).unwrap();
        fs::write(
            project.join("entry.cmd"),
            "@echo off\r\nchcp %1 >nul || exit /b 51\r\nchcp >before.txt\r\n\
             call demo.cmd -- --target --config-dir other \"\" \"a b\"\r\n\
             set \"result=%errorlevel%\"\r\nchcp >after.txt\r\nexit /b %result%\r\n",
        )
        .unwrap();
        let entry = root.join("entry.ps1");
        fs::write(&entry, r#"$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $env:PROBE_PROJECT
if ($env:PROBE_EMPTY_PATH) { $env:PATH = $env:PROBE_EMPTY_PATH }
& .\demo.ps1 '--' '--target' '--config-dir' 'other' '' 'a b' 'quote"value' 'trailing\' 'slash\"quote' ("slash\" + [char]10) ("line" + [char]10)
exit $LASTEXITCODE
"#).unwrap();
        let path = std::env::join_paths(
            std::iter::once(root.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let cmd_shell = |search_path: &std::ffi::OsStr| {
            let mut cmd = Command::new("cmd.exe");
            cmd.current_dir(&project)
                .env("PATH", search_path)
                .env("PROBE_CONFIG", &encoded)
                .env("PROBE_PROJECT", &project)
                .env_remove("PROBE_PS")
                .env_remove("NoDefaultCurrentDirectoryInExePath")
                .env_remove("ERRORLEVEL")
                .creation_flags(0x08000000)
                .args(["/D", "/V:ON", "/C"]);
            cmd
        };
        // Leave only the project decoy (exit 91) within CMD's default search.
        // Use a real empty directory, since an empty PATH element can mean cwd.
        let empty = root.join("empty");
        fs::create_dir(&empty).unwrap();
        check_missing(cmd_shell(empty.as_os_str()).arg(r".\demo.cmd"), "cmd.exe").unwrap();

        for code_page in ["437", "936", "65001"] {
            check_streams(cmd_shell(&path).args(["entry.cmd", code_page]), code_page);
            let before = fs::read(project.join("before.txt")).unwrap();
            assert!(String::from_utf8_lossy(&before).contains(code_page));
            assert_eq!(fs::read(project.join("after.txt")).unwrap(), before);
        }
        // CALL observes ERRORLEVEL inside the driver. Direct /C returns the
        // status of the batch file to the invoking process.
        check_streams(
            cmd_shell(&path).raw_arg(r#".\demo.cmd -- --target --config-dir other "" "a b""#),
            "cmd.exe /C",
        );
        for program in ["powershell.exe", "pwsh.exe"] {
            let mut cmd = Command::new(program);
            cmd.env("PATH", &path)
                .env("PROBE_CONFIG", &encoded)
                .env("PROBE_PROJECT", &project)
                .current_dir(&root)
                .env("PROBE_PS", "1")
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&entry);
            // Keep PATH for finding the shell itself. Restrict it inside the child.
            match check_missing(cmd.env("PROBE_EMPTY_PATH", &empty), program) {
                Err(e) if program == "pwsh.exe" && e.kind() == std::io::ErrorKind::NotFound => {
                    continue;
                }
                result => result.unwrap(),
            }
            check_streams(cmd.env_remove("PROBE_EMPTY_PATH"), program);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn f12_proxy_cmd_uses_only_path_and_keeps_the_callers_code_page() {
        let state = std::env::temp_dir().join("O'Connor %PATH%! 中文");
        let files = grant_shims(&state, "demo", true).unwrap();
        let cmd = std::str::from_utf8(&files[1]).unwrap();
        assert!(cmd.contains("%%~$PATH:I"), "{cmd}");
        assert!(cmd.contains("if not defined _shine_proxy_exe exit /b 127"));
        assert!(cmd.contains("\"%_shine_proxy_exe%\" env proxy __launch "));
        assert!(!cmd.to_ascii_lowercase().contains("chcp"));
    }

    #[test]
    fn f12_proxy_powershell_doubles_backslashes_only_at_absolute_end() {
        let files = grant_shims(&std::env::temp_dir(), "demo", true).unwrap();
        let ps = std::str::from_utf8(&files[2]).unwrap();
        assert!(ps.contains(r"'(\\+)\z'"), "{ps}");
        assert!(!ps.contains(r"'(\\+)$'"));
    }

    #[test]
    fn f12_proxy_grant_templates_require_one_complete_generation() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use clap::Parser;
        let state = std::env::temp_dir().join("O'Connor %PATH%! 中文");
        let target = state.join("external-target");
        let bytes = grant_shims(&state, "demo", true).unwrap();
        let text: Vec<_> = bytes
            .iter()
            .map(|s| std::str::from_utf8(s).unwrap())
            .collect();
        assert_eq!(text.len(), 3);
        for shim in &text {
            assert!(!shim.contains("--target") && !shim.contains("external-target"));
        }
        assert!(text[0].ends_with(" env proxy __launch -- 'demo' \"$@\"\n"));
        assert!(
            text[1].is_ascii(),
            "CMD must be independent of the active code page"
        );
        assert!(text[1].contains("DisableDelayedExpansion\r\n"));
        let encoded = STANDARD.encode(state.to_str().unwrap());
        let cli = crate::commands::Cli::try_parse_from([
            "shine",
            "env",
            "proxy",
            "__launch",
            "--config-dir-base64",
            &encoded,
            "--",
            "demo",
        ])
        .unwrap();
        assert_eq!(cli.startup_config_dir().unwrap(), state.to_str());
        assert!(text[1].ends_with(&format!(
            "env proxy __launch --config-dir-base64 \"{encoded}\" -- demo %*\r\n"
        )));
        assert!(text[2].starts_with("\u{feff}# shine-env-proxy\n"));
        assert!(text[2].contains(&format!("'env', 'proxy', '__launch', '--config-dir-base64', '{encoded}', '--', 'demo') + @($args)")));
        assert!(text[2].contains("CurrentFileSystemLocation.ProviderPath"));
        let image: Vec<_> = bytes
            .into_iter()
            .map(|bytes| {
                Some(FileSnapshot {
                    bytes,
                    mode: Some(0o755),
                })
            })
            .collect();
        verify_grant(&state, "demo", true, &image).unwrap();
        assert!(verify_grant(&state.join("other"), "demo", true, &image).is_err());
        assert!(verify_grant(&state, "other", true, &image).is_err());
        assert!(verify(&state, "demo", Some(&target), true, &image).is_err());
        for index in 0..3 {
            let mut partial = image.clone();
            partial[index] = None;
            assert!(verify_grant(&state, "demo", true, &partial).is_err());
            for format in [Format::Legacy, Format::Bound] {
                let mut mixed = image.clone();
                mixed[index].as_mut().unwrap().bytes =
                    render(&state, "demo", &target, true, format)
                        .unwrap()
                        .remove(index);
                assert!(verify_grant(&state, "demo", true, &mixed).is_err());
                assert!(verify(&state, "demo", Some(&target), true, &mixed).is_err());
            }
        }
        let mut mode = image;
        mode[0].as_mut().unwrap().mode = Some(0o644);
        assert!(verify_grant(&state, "demo", true, &mode).is_err());
        assert!(grant_shims(Path::new("relative"), "demo", false).is_err());
        assert!(grant_shims(&state, "bad;echo", false).is_err());
        let special = grant_shims(&state.join("user’s"), "demo", true).unwrap();
        assert!(!std::str::from_utf8(&special[2]).unwrap().contains("user’s"));
    }
}
