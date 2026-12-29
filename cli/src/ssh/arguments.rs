//! SSH option boundaries, multiplexing selection, and transport argv.
use super::*;

/// Single-letter ssh options that consume a separate value, per ssh(1).
pub(super) const VALUE_OPTION_LETTERS: &[char] = &[
    'B', 'b', 'c', 'D', 'E', 'e', 'F', 'I', 'i', 'J', 'L', 'l', 'm', 'O', 'o', 'p', 'Q', 'R', 'S',
    'W', 'w',
];

pub(super) struct ParsedSshArgs {
    pub options: Vec<String>,
    pub use_private_master: bool,
    pub request_tty: bool,
    pub host: String,
    pub remote_command: Vec<String>,
}

/// Splits a raw `shine ssh` argument list into ssh options, the destination,
/// and an optional remote command, preserving the user's option tokens. An
/// explicit `--` may be used to disambiguate; it is consumed here and not
/// forwarded to the real `ssh` invocation.
pub(super) fn split_ssh_args(args: &[String]) -> Result<ParsedSshArgs> {
    let mut user_set_control_options = false;
    let mut request_tty = None;
    let mut i = 0;
    while i < args.len() {
        let token = &args[i];
        if token == "--" || token == "-" || !token.starts_with('-') {
            break;
        }

        i += 1;
        let mut letters = token[1..].chars();
        while let Some(letter) = letters.next() {
            match letter {
                't' => request_tty = Some(true),
                'T' => request_tty = Some(false),
                _ => {}
            }
            if !VALUE_OPTION_LETTERS.contains(&letter) {
                continue;
            }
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
            if letter == 'o' && request_tty.is_none() {
                // ssh applies the first -o setting, but a later -t/-T overrides it.
                request_tty = tty_setting(value);
            }
            break;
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
        // Windows OpenSSH can fail streamlocal forwarding with a private
        // ControlMaster. Leave explicit user options intact on every host.
        use_private_master: cfg!(unix) && !user_set_control_options,
        request_tty: request_tty.unwrap_or(false),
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

fn tty_setting(value: &str) -> Option<bool> {
    let mut fields = value.split(['=', ' ', '\t']).filter(|s| !s.is_empty());
    if !fields.next()?.eq_ignore_ascii_case("RequestTTY") {
        return None;
    }
    let mode = fields.next()?.trim_matches(['\'', '"']);
    Some(mode.eq_ignore_ascii_case("yes") || mode.eq_ignore_ascii_case("force"))
}

/// Private master settings, when present, precede the user's options.
/// Keep those options verbatim and in order, followed by `-t`, `-R`,
/// the destination and the wrapped remote command.
pub(super) fn build_ssh_invocation_args(
    ssh_options: &[String],
    remote_sock: &str,
    local_forward_target: &str,
    control_path: Option<&std::path::Path>,
    host: &str,
    wrapped_command: &str,
) -> Vec<String> {
    let mut args = Vec::new();
    // OpenSSH takes the first ControlPersist value. A private control path
    // must expire with the session, even if later options request persistence.
    // Keep using it for transfers; replaying a space-containing -o value
    // instead could force rsync to fall back to scp (ADR 0011).
    if let Some(control_path) = control_path {
        args.push("-o".to_string());
        args.push("ControlPersist=no".to_string());
        args.push("-o".to_string());
        args.push("ControlMaster=auto".to_string());
        args.push("-o".to_string());
        args.push(format!("ControlPath={}", control_path.display()));
    }
    args.extend_from_slice(ssh_options);
    args.push("-t".to_string());
    args.push("-R".to_string());
    args.push(format!("{remote_sock}:{local_forward_target}"));
    args.push(host.to_string());
    args.push(wrapped_command.to_string());
    args
}

/// Windows OpenSSH can report success for failed commands with a PTY.
/// Request one only for a login. Keep explicit SSH options for single commands.
pub(super) fn build_windows_ssh_invocation_args(
    ssh_options: &[String],
    host: &str,
    wrapped_command: &str,
    interactive: bool,
) -> Vec<String> {
    let mut args = ssh_options.to_vec();
    if interactive {
        args.push("-t".to_string());
    } else {
        // An earlier -t, -T or RequestTTY takes precedence over this default.
        args.push("-oRequestTTY=no".to_string());
    }
    args.push(host.to_string());
    args.push(wrapped_command.to_string());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tty_requests_follow_ssh_option_boundaries_and_order() {
        for (args, expected) in [
            (&["-vtt", "dev"][..], true),
            (&["-tT", "dev"], false),
            (&["-o", "requesttty 'force'", "dev"], true),
            (&["-oRequestTTY=yes", "-T", "dev"], false),
            (&["-oRequestTTY=no", "-oRequestTTY=force", "dev"], false),
            (&["-oRequestTTY=no", "-t", "dev"], true),
            (&["-i", "-t", "-Ftest", "--", "dev", "-tt"], false),
        ] {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
            assert_eq!(
                split_ssh_args(&args).unwrap().request_tty,
                expected,
                "{args:?}"
            );
        }
    }

    #[test]
    fn private_master_is_unix_only_and_respects_explicit_multiplexing() {
        for (args, user_control) in [
            (&["dev"][..], false),
            (&["-vS/tmp/x", "dev"][..], true),
            (&["-o", "controlpath /tmp/x", "dev"], true),
            (&["-oControlMaster=auto", "dev"], true),
            (&["-o", "ControlPersist=60", "dev"], false),
            (&["-ocontrolpersist yes", "-S/tmp/x", "dev"], true),
            (&["-p", "2222", "-oPort=22", "dev"], false),
            (&["-i", "-S/tmp/x", "-F", "ControlPathFile", "dev"], false),
            (&["--", "dev", "-S", "/tmp/x"], false),
        ] {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
            let parsed = split_ssh_args(&args).unwrap();
            assert_eq!(
                parsed.use_private_master,
                cfg!(unix) && !user_control,
                "{args:?}"
            );
            if user_control {
                assert_eq!(parsed.options, args[..args.len() - 1]);
            }
        }
    }
}
