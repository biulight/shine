//! CLI display policy over the shared literal encoders.

/// Single-quotes `value` for POSIX shells. The only character a single-quoted string cannot
/// contain is `'`, which is closed, escaped, and reopened as `'\''`.
pub(crate) use shine_core::shell_quote::posix_single_quote as single_quote;

/// Zsh expands a leading `=command` to its path even in argument position.
pub(crate) fn quote_if_needed(value: &str) -> String {
    if !value.is_empty() && !value.starts_with('=') && value.chars().all(is_shell_safe) {
        value.to_string()
    } else {
        single_quote(value)
    }
}

/// One argument in a suggested command: PowerShell on Windows, POSIX elsewhere.
/// This is display policy; execution continues to use the original argv.
pub(crate) fn command_arg(value: &str) -> String {
    if !cfg!(windows) {
        return quote_if_needed(value);
    }
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':'))
    {
        value.to_owned()
    } else {
        shine_core::shell_quote::powershell_single_quote(value)
    }
}

/// A program in a displayed command, rather than a positional argument.
pub(crate) fn command_program(value: &str) -> String {
    if cfg!(windows) {
        format!(
            "& {}",
            shine_core::shell_quote::powershell_single_quote(value)
        )
    } else {
        posix_program(value)
    }
}

/// Task previews must use PATH even when zsh would interpret the program itself.
pub(crate) fn task_program(value: &str) -> String {
    // Builtins and reserved words reported by a clean zsh (`enable; enable -r`).
    const ZSH_COMMAND_WORDS: &str = "
        ! - . : [ [[ { } alias autoload bg bindkey break builtin bye case cd chdir command
        compadd comparguments compcall compctl compdescribe compfiles compgroups compquote compset
        comptags comptry compvalues continue coproc declare dirs disable disown do done echo echotc
        echoti elif else emulate enable end esac eval exec exit export false fc fg fi float for
        foreach function functions getln getopts hash history if integer jobs kill let limit local
        log logout nocorrect noglob popd print printf private pushd pushln pwd r read readonly
        rehash repeat return sched select set setopt shift source suspend test then time times trap
        true ttyctl type typeset ulimit umask unalias unfunction unhash unlimit unset unsetopt
        until vared wait whence where which while zcompile zformat zle zmodload zparseopts
        zregexparse zstyle";
    if cfg!(unix)
        && ZSH_COMMAND_WORDS
            .split_ascii_whitespace()
            .any(|word| word == value)
    {
        // Some env implementations consume a leading '-' even after '--'.
        if value == "-" {
            return "/usr/bin/env PATH=\"$PATH\" -".to_owned();
        }
        return format!("/usr/bin/env {}", command_arg(value));
    }
    command_program(value)
}

pub(crate) fn posix_program(value: &str) -> String {
    if value.contains('=')
        || matches!(
            value,
            "case"
                | "do"
                | "done"
                | "elif"
                | "else"
                | "esac"
                | "fi"
                | "for"
                | "if"
                | "in"
                | "then"
                | "until"
                | "while"
                | "function"
                | "select"
                | "time"
        )
    {
        single_quote(value)
    } else {
        quote_if_needed(value)
    }
}

/// Final positional operands in a suggested Shine command. Put options before
/// this text so `--` can protect leading hyphens without changing their values.
pub(crate) fn command_positionals(values: &[&str]) -> String {
    let operands = values
        .iter()
        .map(|value| command_arg(value))
        .collect::<Vec<_>>()
        .join(" ");
    if values.iter().any(|value| value.starts_with('-')) {
        format!("-- {operands}")
    } else {
        operands
    }
}

/// Characters allowed in a bare argument after checking its prefix.
fn is_shell_safe(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '-' | '.' | '/' | ':' | ',' | '=' | '@' | '%' | '+')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn task_preview_covers_the_system_zsh_builtins_and_reserved_words() {
        let output = std::process::Command::new("/bin/zsh")
            .args(["-f", "-c", "enable; enable -r"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        for word in std::str::from_utf8(&output.stdout).unwrap().lines() {
            assert!(task_program(word).starts_with("/usr/bin/env "), "{word}");
        }
    }

    #[test]
    fn quote_if_needed_leaves_plain_values_unquoted() {
        assert_eq!(quote_if_needed("hello"), "hello");
        assert_eq!(quote_if_needed("host:/var/www/"), "host:/var/www/");
        assert_eq!(quote_if_needed("KEY=value"), "KEY=value");
        assert_eq!(quote_if_needed("--mode=prod"), "--mode=prod");
    }

    #[test]
    fn quote_if_needed_protects_leading_equals_from_zsh_expansion() {
        assert_eq!(quote_if_needed("=git"), "'=git'");
        assert_eq!(quote_if_needed("="), "'='");
        assert_eq!(quote_if_needed("==1.2.3"), "'==1.2.3'");
    }

    #[test]
    fn quote_if_needed_quotes_empty_and_unsafe_values() {
        assert_eq!(quote_if_needed(""), "''");
        assert_eq!(quote_if_needed("it's"), "'it'\\''s'");
        assert_eq!(quote_if_needed("a b"), "'a b'");
    }
}
