//! SSH option boundaries, multiplexing selection, and transport argv.
use super::*;

/// Single-letter ssh options that consume a separate value, per ssh(1).
pub(super) const VALUE_OPTION_LETTERS: &[char] = &[
    'B', 'b', 'c', 'D', 'E', 'e', 'F', 'I', 'i', 'J', 'L', 'l', 'm', 'O', 'o', 'p', 'Q', 'R', 'S',
    'W', 'w',
];

pub(super) struct ParsedSshArgs {
    pub options: Vec<String>,
    pub user_set_control_options: bool,
    pub host: String,
    pub remote_command: Vec<String>,
}

/// Splits a raw `shine ssh` argument list into ssh options, the destination,
/// and an optional remote command, preserving the user's option tokens. An
/// explicit `--` may be used to disambiguate; it is consumed here and not
/// forwarded to the real `ssh` invocation.
pub(super) fn split_ssh_args(args: &[String]) -> Result<ParsedSshArgs> {
    let mut user_set_control_options = false;
    let mut i = 0;
    while i < args.len() {
        let token = &args[i];
        if token == "--" || token == "-" || !token.starts_with('-') {
            break;
        }

        i += 1;
        let mut letters = token[1..].chars();
        if let Some(letter) = letters.find(|letter| VALUE_OPTION_LETTERS.contains(letter)) {
            let value = if letters.as_str().is_empty() {
                let value = args
                    .get(i)
                    .with_context(|| format!("ssh option {token} requires a value"))?;
                i += 1;
                value.as_str()
            } else {
                letters.as_str()
            };
            user_set_control_options |=
                letter == 'S' || (letter == 'o' && is_control_setting(value));
        }
    }

    let options = args[..i].to_vec();
    if args.get(i).is_some_and(|token| token == "--") {
        i += 1;
    }
    let Some(host) = args.get(i) else {
        bail!("no SSH destination given; usage: shine ssh [SSH_ARGS]... <HOST> [COMMAND]");
    };
    let remote_command = args[i + 1..].to_vec();
    Ok(ParsedSshArgs {
        options,
        user_set_control_options,
        host: host.clone(),
        remote_command,
    })
}

fn is_control_setting(value: &str) -> bool {
    let key = value
        .trim_start()
        .split(['=', ' ', '\t'])
        .next()
        .unwrap_or_default();
    key.eq_ignore_ascii_case("ControlMaster") || key.eq_ignore_ascii_case("ControlPath")
}

/// Assembles the argument list passed to the `ssh` binary: the user's own
/// options first (untouched, per module docs), then our `-t`/`-R` forward,
/// the destination, and the wrapped remote command. Kept as a pure function
/// so the composition can be unit-tested without spawning a real `ssh`.
pub(super) fn build_ssh_invocation_args(
    ssh_options: &[String],
    remote_sock: &str,
    local_forward_target: &str,
    control_path: Option<&std::path::Path>,
    host: &str,
    wrapped_command: &str,
) -> Vec<String> {
    let mut args = ssh_options.to_vec();
    // Enable connection multiplexing so a later `rsync`/`scp` child can reuse
    // this authenticated master connection (ADR 0011). Only injected when the
    // user didn't set their own ControlMaster/ControlPath.
    if let Some(control_path) = control_path {
        args.push("-o".to_string());
        args.push("ControlMaster=auto".to_string());
        args.push("-o".to_string());
        args.push(format!("ControlPath={}", control_path.display()));
        args.push("-o".to_string());
        args.push("ControlPersist=60".to_string());
    }
    args.push("-t".to_string());
    args.push("-R".to_string());
    args.push(format!("{remote_sock}:{local_forward_target}"));
    args.push(host.to_string());
    args.push(wrapped_command.to_string());
    args
}

/// Windows does not receive a transfer listener, so its SSH invocation is a
/// deliberately small normal TTY session followed by one opaque PowerShell
/// command. Keeping the encoded payload as a single argv item prevents CMD
/// from seeing secret values or PowerShell metacharacters.
pub(super) fn build_windows_ssh_invocation_args(
    ssh_options: &[String],
    host: &str,
    wrapped_command: &str,
) -> Vec<String> {
    let mut args = ssh_options.to_vec();
    args.push("-t".to_string());
    args.push(host.to_string());
    args.push(wrapped_command.to_string());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_multiplexing_only_at_ssh_option_boundaries() {
        for (args, expected) in [
            (&["-vS/tmp/x", "dev"][..], true),
            (&["-o", "controlpath /tmp/x", "dev"], true),
            (&["-oControlMaster=auto", "dev"], true),
            (&["-p", "2222", "-oPort=22", "dev"], false),
            (&["-i", "-S/tmp/x", "-F", "ControlPathFile", "dev"], false),
            (&["--", "dev", "-S", "/tmp/x"], false),
        ] {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
            assert_eq!(
                split_ssh_args(&args).unwrap().user_set_control_options,
                expected,
                "{args:?}"
            );
        }
    }
}
