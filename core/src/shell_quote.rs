//! Internal literal encoders shared by CLI rendering and runtime templates.
//! Callers own input validation, path normalization, expression expansion and argv policy.

/// Encode one literal POSIX shell word, including its quote delimiters.
pub fn posix_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Encode a PowerShell single-quoted literal, including its delimiters.
pub fn powershell_single_quote(value: &str) -> String {
    format!("'{}'", powershell_single_quote_contents(value))
}

/// Encode only the contents for templates that already supply quote delimiters.
/// This does not encode a CMD argument or a PowerShell expression.
pub fn powershell_single_quote_contents(value: &str) -> String {
    value.replace('\'', "''")
}

/// Launch a fixed application with a pre-quoted PowerShell argument list and
/// the caller's remaining arguments. Both fragments must be trusted script text.
pub fn powershell_application_body(program: &str, argv: &str) -> String {
    // A final LF is part of the argument. Only double the backslashes that
    // immediately precede the closing quote at the absolute end.
    powershell_process_body(program, argv, "", true, r"\z")
}

pub(crate) fn powershell_process_body(
    program: &str,
    argv: &str,
    child_env: &str,
    current_location: bool,
    end_anchor: &str,
) -> String {
    let working_dir = if current_location {
        "$start.WorkingDirectory = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath\n"
    } else {
        ""
    };
    format!(
        // PowerShell 5.1's native binder drops empty args and consumes `--`.
        // Encode the Windows argv explicitly and inherit the caller's stdio.
        r#"$shine = Get-Command {program} -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $shine) {{ exit 127 }}
function ConvertTo-ShineArgument([string]$value) {{
  $escaped = [regex]::Replace($value, '(\\*)"', '$1$1\"')
  $escaped = [regex]::Replace($escaped, '(\\+){end_anchor}', '$1$1')
  return '"' + $escaped + '"'
}}
$argv = @({argv}) + @($args)
$start = New-Object System.Diagnostics.ProcessStartInfo
$start.FileName = $shine.Source
$start.UseShellExecute = $false
{working_dir}{child_env}$start.Arguments = ($argv | ForEach-Object {{ ConvertTo-ShineArgument $_ }}) -join ' '
$process = New-Object System.Diagnostics.Process
$process.StartInfo = $start
try {{
  [void]$process.Start()
  $process.WaitForExit()
  $code = $process.ExitCode
}} finally {{ $process.Dispose() }}
exit $code
"#,
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn posix_literals_reach_the_shell_as_one_unchanged_argument() {
        for value in [
            "",
            "a b",
            "O'Connor",
            "$HOME/${x}",
            "`cmd`; & | < > ( )",
            "C:\\dir\\file",
            "line\nnext\r\t",
            "中文",
        ] {
            let output = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    &format!(
                        "set -- {}; test \"$#\" = 1 && printf '%s' \"$1\"",
                        posix_single_quote(value)
                    ),
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, value.as_bytes());
            assert!(output.stderr.is_empty());
        }
    }
}
