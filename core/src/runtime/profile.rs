use super::path_text::strip_windows_verbatim_prefix;
use crate::runtime::{CoreRuntime, FileSystemHost, ShellType};
use crate::shell_quote::posix_single_quote as single_quote;
use crate::shell_quote::powershell_single_quote_contents;
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const SHELL_SENTINEL_START: &str = "# >>> shine >>>";
pub const SHELL_SENTINEL_END: &str = "# <<< shine <<<";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathUpdateStatus {
    AlreadyConfigured,
    Updated(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellConfigUpdate {
    pub profile_updated: bool,
    pub config_status: PathUpdateStatus,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellProfileRemoval {
    pub config_paths: Vec<PathBuf>,
    pub managed_profiles: Vec<PathBuf>,
    /// Profiles rewritten to retain commands outside a targeted uninstall.
    pub refreshed_paths: Vec<PathBuf>,
}

pub fn managed_shell_profile_path(shine_dir: &Path, shell: ShellType) -> PathBuf {
    shine_dir
        .join("shell")
        .join(managed_profile_filename(shell))
}

fn managed_profile_filename(shell: ShellType) -> &'static str {
    match shell {
        ShellType::Fish => "config.fish",
        ShellType::PowerShell => "profile.ps1",
        ShellType::Bash | ShellType::Zsh | ShellType::Elvish => "profile.sh",
    }
}

fn home_relative_path(path: &Path, home_dir: &Path) -> String {
    match path.strip_prefix(home_dir) {
        Ok(relative) => format!("$HOME/{}", relative.display()),
        Err(_) => path.display().to_string(),
    }
}

pub struct ManagedShellProfile {
    pub path: PathBuf,
    generated: Vec<String>,
}

impl ManagedShellProfile {
    pub fn matches(&self, bytes: &[u8]) -> bool {
        self.generated
            .iter()
            .any(|generated| crate::install::eol_eq(bytes, generated.as_bytes()))
    }
}

impl<H: super::FileSystemObservationHost> CoreRuntime<H> {
    pub async fn managed_shell_profiles(&self) -> Result<Vec<ManagedShellProfile>> {
        let ctx = self.context();
        let commands = self.installed_profile_commands(None).await?;
        let mut profiles = BTreeMap::<_, Vec<_>>::new();
        for shell in ShellType::ALL {
            let versions = profiles
                .entry(managed_shell_profile_path(&ctx.shine_dir, shell))
                .or_default();
            let profile = profile_for_commands(shell, &ctx.bin_dir, &ctx.home_dir, &commands);
            if let Some(previous) = previous_bash_profile(&profile) {
                versions.push(previous);
            }
            if let Some(previous) = profile.strip_prefix('\u{feff}') {
                versions.push(previous.to_owned());
            }
            versions.push(profile);
            if shell == ShellType::Fish && commands.values().any(Option::is_some) {
                // Older Fish profiles sourced the launcher even for transformed Live scripts.
                let names = commands.keys().cloned().collect::<Vec<_>>();
                versions.push(managed_profile_snippet(
                    shell,
                    &ctx.bin_dir,
                    &ctx.home_dir,
                    &names,
                ));
            }
        }
        Ok(profiles
            .into_iter()
            .map(|(path, generated)| ManagedShellProfile { path, generated })
            .collect())
    }
}

pub(super) fn managed_profile_snippet(
    shell: ShellType,
    bin_dir: &Path,
    home_dir: &Path,
    source_commands: &[String],
) -> String {
    let commands = source_commands
        .iter()
        .cloned()
        .map(|name| (name, None))
        .collect();
    profile_for_commands(shell, bin_dir, home_dir, &commands)
}

pub(super) fn profile_for_commands(
    shell: ShellType,
    bin_dir: &Path,
    home_dir: &Path,
    source_commands: &super::shell::ProfileCommands,
) -> String {
    let bin = home_relative_path(bin_dir, home_dir);
    let quoted_bin = escape_shell_path_double_quoted(&bin, shell);
    let mut body = match shell {
        ShellType::Fish => format!("fish_add_path \"{quoted_bin}\""),
        ShellType::PowerShell => powershell_path_snippet(&bin),
        _ => format!(
            "if [[ \":$PATH:\" != *\":{quoted_bin}:\"* ]]; then\n  export PATH=\"{quoted_bin}:$PATH\"\nfi"
        ),
    };
    for (command, live_target) in source_commands {
        match shell {
            ShellType::Fish => {
                if let Some(target) = live_target {
                    let root = home_relative_path(bin_dir.parent().unwrap_or(bin_dir), home_dir);
                    let root = escape_shell_path_double_quoted(&root, shell);
                    let target = escape_shell_path_double_quoted(target, shell);
                    body.push_str(&format!(r#"
function {command}
  set -l __shine_source (command shine --config-dir "{root}" __shell-render --source-command -- "{target}")
  or return $status
  builtin test (builtin count $__shine_source) -eq 1; or return 1
  builtin source "$__shine_source" $argv
end"#));
                } else {
                    body.push_str(&format!(
                        "\nfunction {command}\n  source \"{quoted_bin}/{command}\" $argv\nend"
                    ));
                }
            }
            ShellType::PowerShell => {
                let script = if cfg!(windows) {
                    format!("{command}.ps1")
                } else {
                    command.clone()
                };
                body.push_str(&format!(
                    "\nfunction {command} {{ . (Join-Path $shineBin '{}') @args }}",
                    powershell_single_quote_contents(&script)
                ));
            }
            _ => body.push_str(&format!(
                "\n{command}() {{ source \"{quoted_bin}/{command}\" \"$@\"; }}"
            )),
        }
    }
    if let Some(completion) = completion_registration_snippet(shell) {
        body.push_str(completion);
    }
    // Windows PowerShell 5.1 reads a BOM-less script in the system code page.
    // This file belongs entirely to Shine, unlike the user's startup file.
    if shell == ShellType::PowerShell && !body.is_ascii() {
        body.insert(0, '\u{feff}');
    }
    format!("{body}\n")
}

pub(super) fn is_legacy_inline_loader(
    block: &str,
    shell: ShellType,
    bin_dir: &Path,
    home: &Path,
    commands: &[String],
) -> bool {
    let normalized = block.replace("\r\n", "\n");
    let Some(body) = normalized
        .strip_prefix(&format!("{SHELL_SENTINEL_START}\n"))
        .and_then(|s| s.strip_suffix(&format!("\n{SHELL_SENTINEL_END}")))
    else {
        return false;
    };
    let default_bin = home.join(".shine/bin");
    [bin_dir, &default_bin].into_iter().any(|bin| {
        [commands, &[]].into_iter().any(|commands| {
            let generated = managed_profile_snippet(shell, bin, home, commands);
            if previous_bash_profile(&generated)
                .is_some_and(|previous| body == previous.trim_end_matches('\n'))
            {
                return true;
            }
            let generated = generated
                .trim_start_matches('\u{feff}')
                .trim_end_matches('\n');
            body == generated
                || completion_registration_snippet(shell)
                    .and_then(|suffix| generated.strip_suffix(suffix))
                    == Some(body)
        })
    })
}

// Bash 3.2 can silently skip a process substitution passed to source. Capture
// only successful output, keeping the scratch variable in the subshell.
const BASH_COMPLETION: &str = r#"
if command -v shine >/dev/null 2>&1; then
  builtin eval -- "$(
    __shine_completion=$(COMPLETE=bash shine) && builtin printf '%s' "$__shine_completion"
  )"
fi"#;

// Self-uninstall and inline migration must still recognize the exact old body.
fn previous_bash_profile(profile: &str) -> Option<String> {
    let prefix = profile.strip_suffix('\n')?.strip_suffix(BASH_COMPLETION)?;
    Some(format!(
        "{prefix}\nif command -v shine >/dev/null 2>&1; then\n  source <(COMPLETE=bash shine)\nfi\n"
    ))
}

fn completion_registration_snippet(shell: ShellType) -> Option<&'static str> {
    match shell {
        ShellType::Bash => Some(BASH_COMPLETION),
        ShellType::Zsh => Some(
            "\nif command -v shine >/dev/null 2>&1; then\n  if (( ! $+functions[compdef] )); then\n    autoload -Uz compinit\n    compinit -i\n  fi\n  source <(COMPLETE=zsh shine)\nfi",
        ),
        ShellType::PowerShell => Some(
            "\nif (Get-Command shine -ErrorAction SilentlyContinue) { $env:COMPLETE = 'powershell'; shine | Out-String | Invoke-Expression; Remove-Item Env:\\COMPLETE -ErrorAction SilentlyContinue }",
        ),
        ShellType::Fish | ShellType::Elvish => None,
    }
}

pub fn supports_completion_registration(shell: ShellType) -> bool {
    completion_registration_snippet(shell).is_some()
}

pub(super) fn shell_config_snippet(
    shell: ShellType,
    profile_path: &Path,
    home_dir: &Path,
) -> String {
    let original = original_shell_loader(shell, profile_path, home_dir);
    if shell != ShellType::PowerShell || original.is_ascii() {
        return original;
    }
    // Keep the user's encoding and all bytes outside our block. Use UTF-16
    // code units, including surrogate pairs, without evaluating path text.
    let path = home_relative_path(profile_path, home_dir);
    let path = strip_windows_verbatim_prefix(&path);
    let (prefix, path, suffix) = if let Some(relative) = path.strip_prefix("$HOME/") {
        ("(Join-Path $HOME ", relative, ")")
    } else {
        ("", path.as_str(), "")
    };
    let units = path
        .encode_utf16()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{SHELL_SENTINEL_START}\n. {prefix}(-join [char[]]({units})){suffix}\n{SHELL_SENTINEL_END}\n"
    )
}

pub(super) fn original_shell_loader(
    shell: ShellType,
    profile_path: &Path,
    home_dir: &Path,
) -> String {
    let profile = home_relative_path(profile_path, home_dir);
    let body = match shell {
        ShellType::PowerShell => format!(". {}", powershell_path_expr(&profile)),
        _ => format!("source {}", shell_quote_expand_home(&profile, shell)),
    };
    format!("{SHELL_SENTINEL_START}\n{body}\n{SHELL_SENTINEL_END}\n")
}

fn powershell_path_snippet(bin: &str) -> String {
    let assignment = powershell_bin_assignment(bin);
    format!(
        "{assignment}\n$shinePathEntries = $env:Path -split [System.IO.Path]::PathSeparator\nif ($shinePathEntries -notcontains $shineBin) {{\n  $env:Path = \"$shineBin$([System.IO.Path]::PathSeparator)$env:Path\"\n}}"
    )
}

fn powershell_bin_assignment(bin: &str) -> String {
    let bin = strip_windows_verbatim_prefix(bin);
    let normalized = bin.replace('\\', "/");
    if let Some(relative) = normalized.strip_prefix("$HOME/") {
        format!(
            "$shineBin = Join-Path $HOME '{}'",
            powershell_single_quote_contents(relative)
        )
    } else if normalized == "$HOME" {
        "$shineBin = $HOME".to_string()
    } else {
        format!("$shineBin = '{}'", powershell_single_quote_contents(&bin))
    }
}

pub fn shell_source_command(shell: ShellType, path: &Path) -> String {
    match shell {
        ShellType::PowerShell => format!(". {}", powershell_quote(path)),
        _ => format!("source {}", shell_quote(path)),
    }
}

fn shell_quote(path: &Path) -> String {
    single_quote(&path.display().to_string())
}

fn powershell_quote(path: &Path) -> String {
    format!(
        "'{}'",
        powershell_single_quote_contents(&strip_windows_verbatim_prefix(
            &path.display().to_string()
        ))
    )
}

fn escape_shell_path_double_quoted(value: &str, shell: ShellType) -> String {
    let (prefix, literal) = if value == "$HOME" {
        ("$HOME", "")
    } else if let Some(relative) = value.strip_prefix("$HOME/") {
        ("$HOME/", relative)
    } else {
        ("", value)
    };
    let mut escaped = literal
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$");
    if shell != ShellType::Fish {
        escaped = escaped.replace('`', "\\`");
    }
    format!("{prefix}{escaped}")
}

fn shell_quote_expand_home(value: &str, shell: ShellType) -> String {
    if value == "$HOME" || value.starts_with("$HOME/") {
        format!("\"{}\"", escape_shell_path_double_quoted(value, shell))
    } else {
        single_quote(value)
    }
}

fn powershell_path_expr(value: &str) -> String {
    let value = strip_windows_verbatim_prefix(value);
    let normalized = value.replace('\\', "/");
    if let Some(relative) = normalized.strip_prefix("$HOME/") {
        format!(
            "(Join-Path $HOME '{}')",
            powershell_single_quote_contents(relative)
        )
    } else if normalized == "$HOME" {
        "$HOME".to_string()
    } else {
        format!("'{}'", powershell_single_quote_contents(&value))
    }
}

pub(super) fn remove_shell_sentinel(content: &str) -> Result<String> {
    let mut result = content.to_owned();
    if let Some(range) = shell_sentinel_range(content)? {
        result.replace_range(crate::sentinel::expand_removal_range(content, range), "");
    }
    Ok(result)
}

/// Reinsert a detached block only where a surviving boundary identifies its position.
pub(super) fn restore_detached_shell_loader(current: &str, original: &str) -> Option<String> {
    let range =
        crate::sentinel::expand_removal_range(original, shell_sentinel_range(original).ok()??);
    let before = &original[..range.start];
    let after = &original[range.end..];
    let block = &original[range];
    let detached = format!("{before}{after}");
    let mut matches = current.match_indices(&detached);
    let original_position = matches
        .next()
        .filter(|_| !detached.is_empty() && matches.next().is_none());
    let offset = if let Some((start, _)) = original_position {
        start + before.len()
    } else if current.starts_with(before) {
        before.len()
    } else if current.ends_with(after) {
        current.len() - after.len()
    } else {
        return None;
    };
    let (left, right) = current.split_at(offset);
    let separator = if !left.is_empty()
        && left != "\u{feff}"
        && !left.ends_with('\n')
        && !block.starts_with('\n')
    {
        "\n"
    } else {
        ""
    };
    let ending = if !right.is_empty() && !block.ends_with('\n') && !right.starts_with('\n') {
        "\n"
    } else {
        ""
    };
    Some(format!("{left}{separator}{block}{ending}{right}"))
}

/// A sentinel also occurs in other installations. Only the exact loader for this
/// configuration can be detached from a user-owned startup file.
pub(super) fn detach_shell_loader(content: &str, expected: &str) -> Result<Option<String>> {
    let Some(block) = shell_sentinel_block(content)? else {
        return Ok(None);
    };
    anyhow::ensure!(
        block.replace("\r\n", "\n") == expected.trim_end_matches('\n'),
        "Shell loader differs from this configuration; inspect the startup file before retrying"
    );
    Ok(Some(remove_shell_sentinel(content)?))
}

/// Recognize a generated loader from any configuration without evaluating its source line.
/// Parsing only supplies a candidate. The entire block must round-trip through the renderer.
fn account_loader_path(line: &str, shell: ShellType, home: &Path) -> Option<PathBuf> {
    let path = if shell == ShellType::PowerShell {
        let relative = line.strip_prefix(". (Join-Path $HOME ");
        let expr = if let Some(relative) = relative {
            relative.strip_suffix(')')?
        } else {
            line.strip_prefix(". ")?
        };
        let value = if let Some(units) = expr.strip_prefix("(-join [char[]](") {
            let units = units
                .strip_suffix("))")?
                .split(',')
                .map(str::parse::<u16>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            String::from_utf16(&units).ok()?
        } else {
            expr.strip_prefix('\'')?
                .strip_suffix('\'')?
                .replace("''", "'")
        };
        if relative.is_some() {
            home.join(value)
        } else {
            PathBuf::from(value)
        }
    } else if let Some(relative) = line.strip_prefix("source \"$HOME/") {
        let mut chars = relative.strip_suffix('"')?.chars();
        let mut decoded = String::new();
        while let Some(c) = chars.next() {
            decoded.push(if c == '\\' { chars.next()? } else { c });
        }
        home.join(decoded)
    } else {
        PathBuf::from(
            line.strip_prefix("source '")?
                .strip_suffix('\'')?
                .replace("'\\''", "'"),
        )
    };
    (path.is_absolute()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && path.ends_with(managed_shell_profile_path(Path::new(""), shell)))
    .then_some(path)
}

pub fn detach_account_shell_loader(
    content: &str,
    shell: ShellType,
    home: &Path,
    bin: &Path,
) -> Result<Option<String>> {
    let Some(mut range) = shell_sentinel_range(content)? else {
        return Ok(None);
    };
    let block = content[range.clone()].replace("\r\n", "\n");
    let recognized = block
        .lines()
        .nth(1)
        .and_then(|line| account_loader_path(line, shell, home))
        .is_some_and(|path| {
            shell_config_snippet(shell, &path, home).trim_end_matches('\n') == block
                || original_shell_loader(shell, &path, home).trim_end_matches('\n') == block
        });
    anyhow::ensure!(
        recognized || is_legacy_inline_loader(&block, shell, bin, home, &[]),
        "modified or unrecognized Shell loader"
    );
    let tail = &content[range.end..];
    range.end += if tail.starts_with("\r\n") {
        2
    } else {
        usize::from(tail.starts_with('\n'))
    };
    let mut result = content.to_owned();
    result.replace_range(range, "");
    Ok(Some(result))
}

pub(crate) fn shell_sentinel_block(content: &str) -> Result<Option<&str>> {
    Ok(shell_sentinel_range(content)?.map(|range| &content[range]))
}

pub(super) fn shell_sentinel_range(content: &str) -> Result<Option<std::ops::Range<usize>>> {
    let text = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut offset = content.len() - text.len();
    let mut start = None;
    let mut block = None;
    for raw in text.split_inclusive('\n') {
        let line = raw.lines().next().unwrap_or_default();
        if line.contains('\r')
            && line
                .split('\r')
                .any(|part| matches!(part, SHELL_SENTINEL_START | SHELL_SENTINEL_END))
        {
            anyhow::bail!("unsupported line ending in Shine Shell loader");
        }
        if line == SHELL_SENTINEL_START {
            anyhow::ensure!(
                start.is_none() && block.is_none(),
                "ambiguous Shine Shell loader"
            );
            start = Some(offset);
        } else if line == SHELL_SENTINEL_END {
            let from = start.take().context("incomplete Shine Shell loader")?;
            block = Some(from..offset + line.len());
        }
        offset += raw.len();
    }
    anyhow::ensure!(start.is_none(), "incomplete Shine Shell loader");
    Ok(block)
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn install_shell_profile(
        &self,
        force: bool,
        source_commands: &super::shell::ProfileCommands,
    ) -> Result<ShellConfigUpdate> {
        use super::shell::{ShellProfileEdit, prepare_shell_profile_files};
        let edit = if force {
            ShellProfileEdit::ForceRefresh
        } else {
            ShellProfileEdit::Refresh
        };
        let files =
            prepare_shell_profile_files(self.host(), self.context(), source_commands, edit).await?;
        let paths = files
            .iter()
            .map(|file| &file.destination)
            .collect::<Vec<_>>();
        if let Some(owner) = self.shell_file_claim_conflict(&paths).await? {
            anyhow::bail!("Shell profile overlaps a file or transaction path owned by {owner:?}");
        }
        let mut update = ShellConfigUpdate {
            profile_updated: false,
            config_status: PathUpdateStatus::AlreadyConfigured,
        };
        for file in files {
            let bytes = file
                .desired
                .context("Shell profile refresh requires desired content")?;
            self.io()
                .write_atomic(&file.destination, &bytes)
                .await
                .map_err(|error| error.into_anyhow("writing Shell profile"))?;
            if file.ownership == crate::action::ShellProfileFileOwnershipV1::WholeFile {
                update.profile_updated = true;
            } else if update.config_status == PathUpdateStatus::AlreadyConfigured {
                update.config_status = PathUpdateStatus::Updated(file.destination);
            }
        }
        Ok(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_unicode_loader_recognizes_only_exact_current_and_previous_blocks() {
        let shell = ShellType::PowerShell;
        let home = std::env::temp_dir().join("home");
        for base in [home.clone(), std::env::temp_dir()] {
            let root = base.join("新 🌙 ' $dir");
            let path = managed_shell_profile_path(&root, shell);
            let current = shell_config_snippet(shell, &path, &home);
            let old = original_shell_loader(shell, &path, &home);
            assert!(current.is_ascii() && !old.is_ascii());
            let detach = |s: &str| detach_account_shell_loader(s, shell, &home, &root.join("bin"));
            for block in [&current, &old] {
                assert_eq!(
                    detach(&format!("\u{feff}{block}personal\r\n"))
                        .unwrap()
                        .unwrap(),
                    "\u{feff}personal\r\n"
                );
                assert!(detach(&block.replace("\n. ", "\n. extra ")).is_err());
            }
            assert!(detach(&current.replace("[char[]](", "[char[]](0+")).is_err());
            let profile = managed_profile_snippet(shell, &root.join("bin"), &home, &[]);
            assert!(profile.starts_with('\u{feff}'));
        }
    }

    #[test]
    fn account_detach_requires_a_round_trip_of_the_entire_shell_block() {
        let home = std::env::temp_dir().join("user");
        for shell in [
            ShellType::Bash,
            ShellType::Zsh,
            ShellType::Fish,
            ShellType::PowerShell,
            ShellType::Elvish,
        ] {
            let path = managed_shell_profile_path(&home.join("old config's $file"), shell);
            let block = shell_config_snippet(shell, &path, &home);
            let detach = |s: &str| detach_account_shell_loader(s, shell, &home, &home.join("bin"));
            assert_eq!(
                detach(&format!("before\r\n\r\n{block}after"))
                    .unwrap()
                    .unwrap(),
                "before\r\n\r\nafter"
            );
            assert!(
                detach(&block.replace(
                    SHELL_SENTINEL_END,
                    &format!("personal\n{SHELL_SENTINEL_END}")
                ))
                .is_err()
            );
            assert!(detach(&format!("{block}{block}")).is_err());
        }
    }

    #[test]
    fn detach_shell_loader_requires_one_complete_owned_block() {
        let expected = "# >>> shine >>>\nsource current\n# <<< shine <<<\n";
        let crlf = expected.replace('\n', "\r\n");
        assert_eq!(
            detach_shell_loader(&format!("\u{feff}{crlf}user\r\n"), expected)
                .unwrap()
                .as_deref(),
            Some("\u{feff}user\r\n")
        );
        for modified in [
            expected.replace("current", "other"),
            expected.replace(SHELL_SENTINEL_END, ""),
            expected.replace('\n', "\r"),
            format!("echo {expected}"),
            format!("{expected}{expected}"),
        ] {
            assert!(detach_shell_loader(&modified, expected).is_err());
        }
    }

    #[test]
    fn managed_profile_uses_home_relative_bin_path() {
        let home = PathBuf::from("/home/user");
        let bin = home.join(".shine/bin");
        let snippet = managed_profile_snippet(ShellType::Zsh, &bin, &home, &[]);
        assert!(
            snippet.contains("$HOME/.shine/bin"),
            "should use $HOME: {snippet}"
        );
        assert!(!snippet.contains(SHELL_SENTINEL_START));
        assert!(!snippet.contains(SHELL_SENTINEL_END));
    }

    #[test]
    fn managed_profile_uses_absolute_bin_path_when_outside_home() {
        let home = PathBuf::from("/home/user");
        let bin = PathBuf::from("/opt/shine/bin");
        let snippet = managed_profile_snippet(ShellType::Zsh, &bin, &home, &[]);
        assert!(
            snippet.contains("/opt/shine/bin"),
            "should use absolute: {snippet}"
        );
        assert!(!snippet.contains("$HOME"));
    }

    #[test]
    fn snippet_bash_zsh_uses_if_guard() {
        let home = PathBuf::from("/home/user");
        let bin = home.join("bin");
        for shell in [ShellType::Bash, ShellType::Zsh] {
            let snippet = managed_profile_snippet(shell, &bin, &home, &[]);
            assert!(
                snippet.contains("if [["),
                "{shell:?} should have if-guard: {snippet}"
            );
            assert!(snippet.contains("export PATH="));
            let shell_name: &'static str = shell.into();
            assert!(
                snippet.contains(&format!("COMPLETE={shell_name} shine")),
                "{shell:?} should register shine completion: {snippet}"
            );
            if matches!(shell, ShellType::Zsh) {
                assert!(
                    snippet.contains("autoload -Uz compinit"),
                    "zsh completion registration should initialize compinit: {snippet}"
                );
                assert!(
                    snippet.contains("compinit -i"),
                    "zsh completion registration should avoid insecure-dir prompts: {snippet}"
                );
            }
        }
    }

    #[test]
    fn snippet_powershell_registers_completion_but_fish_does_not() {
        let home = PathBuf::from("/home/user");
        let bin = home.join("bin");

        let powershell = managed_profile_snippet(ShellType::PowerShell, &bin, &home, &[]);
        assert!(
            powershell.contains("$env:COMPLETE = 'powershell'"),
            "PowerShell should register shine completion: {powershell}"
        );

        let fish = managed_profile_snippet(ShellType::Fish, &bin, &home, &[]);
        assert!(fish.contains("fish_add_path"), "{fish}");
        assert!(
            !fish.contains("COMPLETE=fish shine"),
            "fish completion should not be changed: {fish}"
        );
        assert!(supports_completion_registration(ShellType::PowerShell));
        assert!(!supports_completion_registration(ShellType::Fish));
        assert!(!supports_completion_registration(ShellType::Elvish));
    }

    #[test]
    fn snippet_source_commands_generate_wrapper_functions() {
        let home = PathBuf::from("/home/user");
        let bin = home.join(".shine/bin");
        let cmds = vec!["setproxy".to_string(), "usetproxy".to_string()];
        for shell in [ShellType::Bash, ShellType::Zsh] {
            let snippet = managed_profile_snippet(shell, &bin, &home, &cmds);
            for command in &cmds {
                let wrapper = format!("{command}() {{ source");
                assert!(
                    snippet
                        .lines()
                        .any(|line| line.trim_start().starts_with(&wrapper)),
                    "{shell:?} missing {wrapper:?}: {snippet}"
                );
            }
        }
        let fish_snippet = managed_profile_snippet(ShellType::Fish, &bin, &home, &cmds);
        assert!(
            fish_snippet.contains("function setproxy"),
            "fish should have setproxy function: {fish_snippet}"
        );
        let powershell_snippet = managed_profile_snippet(ShellType::PowerShell, &bin, &home, &cmds);
        for expected in [
            "$env:Path",
            "function setproxy",
            "Join-Path $shineBin",
            "$shineBin = Join-Path $HOME '.shine/bin'",
        ] {
            assert!(
                powershell_snippet.contains(expected),
                "missing {expected:?}: {powershell_snippet}"
            );
        }
        assert!(
            !powershell_snippet.contains("$shineBin = '$HOME"),
            "{powershell_snippet}"
        );
    }

    #[test]
    fn shell_config_snippet_sources_managed_profile_only() {
        let home = PathBuf::from("/home/user");
        let profile = home.join(".shine/shell/profile.sh");
        let snippet = shell_config_snippet(ShellType::Zsh, &profile, &home);
        assert!(snippet.contains(SHELL_SENTINEL_START));
        assert!(snippet.contains("source \"$HOME/.shine/shell/profile.sh\""));
        assert!(!snippet.contains("export PATH"));
        assert!(!snippet.contains("function setproxy"));
    }

    #[test]
    fn powershell_paths_strip_windows_verbatim_prefix() {
        let assignment = powershell_bin_assignment(r"\\?\D:\Github\Biulight\shine\.shine\bin");
        assert!(assignment.contains(r"D:\Github\Biulight\shine\.shine\bin"));
        assert!(!assignment.contains(r"\\?\"));

        let quoted = powershell_quote(Path::new(r"\\?\D:\Github\Biulight\shine\profile.ps1"));
        assert_eq!(quoted, r"'D:\Github\Biulight\shine\profile.ps1'");
    }

    #[test]
    fn shell_loader_edits_ignore_quoted_markers_and_keep_ambiguous_blocks_blocked() {
        let quote = "printf '%s' '# >>> shine >>>' '# <<< shine <<<'\r\n";
        let block = "# >>> shine >>>\nsource demo\n# <<< shine <<<\n";
        let text = format!("{quote}{block}{quote}");
        assert_eq!(detach_shell_loader(quote, block).unwrap(), None);
        assert_eq!(
            detach_shell_loader(&text, block).unwrap().unwrap(),
            quote.repeat(2)
        );
        for bad in [
            format!("{text}{block}"),
            format!("{quote}{SHELL_SENTINEL_END}"),
        ] {
            assert!(detach_shell_loader(&bad, block).is_err());
        }
    }

    #[test]
    fn removing_sentinel_preserves_surrounding_text_and_line_endings() {
        for (input, expected) in [
            (
                "before\n\n# >>> shine >>>\nexport PATH\n# <<< shine <<<\nafter\n",
                "before\nafter\n",
            ),
            (
                "keep\r\n\r\n# >>> shine >>>\r\nsource x\r\n# <<< shine <<<\r\nafter\r\n",
                "keep\r\n\r\nafter\r\n",
            ),
            ("no sentinel here\n", "no sentinel here\n"),
        ] {
            assert_eq!(remove_shell_sentinel(input).unwrap(), expected, "{input:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn fish_paths_escape_expansion_without_adding_backslashes_to_backticks() {
        let home = std::env::temp_dir().join("shine-fish-home");
        let path = home.join("$literal`name").join("bin");
        let snippet = managed_profile_snippet(ShellType::Fish, &path, &home, &[]);
        assert_eq!(snippet, "fish_add_path \"$HOME/\\$literal`name/bin\"\n");
        let snippet = shell_config_snippet(ShellType::Fish, &path, &home);
        assert!(snippet.contains("source \"$HOME/\\$literal`name/bin\""));
    }

    #[cfg(unix)]
    #[test]
    fn generated_profiles_treat_shell_metacharacters_as_literal_paths() {
        let home = std::env::temp_dir().join(format!("shine-profile-{}", uuid::Uuid::new_v4()));
        let literal = "space ' \" $literal `printf injected` $(printf injected) \\";
        for root in [home.clone(), home.with_extension("external")] {
            let bin = root.join(literal).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("review_command"), "printf '%s' command-ok").unwrap();
            let snippet =
                managed_profile_snippet(ShellType::Bash, &bin, &home, &["review_command".into()]);
            let output = std::process::Command::new("bash")
                .args([
                    "--noprofile",
                    "--norc",
                    "-c",
                    &format!("{snippet}\nprintf '%s\\n' \"$PATH\"; review_command"),
                ])
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .env_remove("literal")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("{}:/usr/bin:/bin\ncommand-ok", bin.display())
            );

            let profile = root.join(literal).join("profile.sh");
            std::fs::write(&profile, "printf '%s' profile-ok").unwrap();
            let snippet = shell_config_snippet(ShellType::Bash, &profile, &home);
            let output = std::process::Command::new("bash")
                .args(["--noprofile", "--norc", "-c", &snippet])
                .env("HOME", &home)
                .env_remove("literal")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, b"profile-ok");
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[cfg(test)]
mod legacy_inline_tests {
    use super::*;
    #[test]
    fn only_complete_generated_legacy_bodies_are_replaceable() {
        let home = Path::new("/home/person");
        let bin = home.join(".shine/bin");
        let test = |body: &str| {
            let block = format!("{SHELL_SENTINEL_START}\n{body}\n{SHELL_SENTINEL_END}");
            is_legacy_inline_loader(
                &block.replace('\n', "\r\n"),
                ShellType::Bash,
                &bin,
                home,
                &[],
            )
        };
        let generated = managed_profile_snippet(ShellType::Bash, &bin, home, &[]);
        assert!(test(generated.trim_end()));
        for body in [
            "\nsource other",
            "# personal\nsource other",
            "  . other",
            "export PERSONAL=1",
        ] {
            assert!(!test(body));
        }
        assert!(!test(&format!("{generated}source other")));
    }
}
