use crate::shell_quote::posix_single_quote as posix_quote;
use crate::shell_quote::powershell_single_quote as powershell_quote;
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::path::Path;

use super::{
    SysProfileRuntimeConfig, external_code_permission_error, require_external_code_permission,
};
use crate::runtime::{
    LoadedSysPreset, SysManifest, SysProfilePhase, SysShellIntegration, SysShellKind,
};

pub(super) const SECTION_PREFIX: &str = "# shine sys/";

pub(crate) struct ComposedSysProfiles {
    pub(crate) login: Vec<u8>,
    pub(crate) pre: Vec<u8>,
    pub(crate) post: Vec<u8>,
}

pub(super) async fn compose_sys_profiles(
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    loaded: &LoadedSysPreset,
    enabled_items: &BTreeSet<String>,
    sys_shell: &str,
) -> Result<ComposedSysProfiles> {
    let shell = SysShellKind::for_profile(sys_shell)?;
    let mut login = Vec::new();
    let mut pre = read_base_profile(config, os_id, SysProfilePhase::Pre).await?;
    let mut post = read_base_profile(config, os_id, SysProfilePhase::Post).await?;

    let mut integrations = Vec::new();
    for (item_order, item) in loaded.manifest.items.iter().enumerate() {
        if !enabled_items.contains(&item.id) {
            continue;
        }
        for (integration_order, integration) in item.shell.iter().enumerate() {
            if integration.shells.contains(&shell) {
                integrations.push((
                    integration.phase,
                    integration.priority,
                    item_order,
                    integration_order,
                    item.id.as_str(),
                    integration,
                ));
            }
        }
    }
    integrations.sort_by_key(|(phase, priority, item_order, integration_order, _, _)| {
        (*phase, *priority, *item_order, *integration_order)
    });

    for (phase, _, _, _, item_id, integration) in integrations {
        let rendered = render_integration(config, os_id, item_id, integration, shell).await?;
        let target = match phase {
            SysProfilePhase::Login => &mut login,
            SysProfilePhase::Pre => &mut pre,
            SysProfilePhase::Post => &mut post,
        };
        append_section(target, item_id, &rendered);
    }

    Ok(ComposedSysProfiles { login, pre, post })
}

impl<H: crate::runtime::FileSystemObservationHost> crate::runtime::CoreRuntime<H> {
    pub(in crate::runtime) async fn enabled_profile_items(
        &self,
        manifest: &SysManifest,
        records: &crate::runtime::SysRunManifest,
        os_id: &str,
        disabling: Option<&str>,
    ) -> Result<BTreeSet<String>> {
        let mut enabled = BTreeSet::new();
        let mut missing = BTreeSet::new();
        let mut plain = BTreeSet::new();
        for entry in records.entries.iter().filter(|entry| {
            entry.os_id == os_id
                && !entry.managed
                && entry.profile_enabled
                && disabling != Some(entry.item_id.as_str())
        }) {
            let item = manifest.items.iter().find(|item| {
                item.id == entry.item_id && item.mode == crate::runtime::SysItemMode::Init
            });
            match item {
                Some(item) if !item.shell.is_empty() => {
                    if item.integrates_with(self.context().shell.into()) {
                        records.unique_entry(os_id, &entry.item_id)?;
                        enabled.insert(entry.item_id.clone());
                    }
                }
                Some(_) => {
                    plain.insert(entry.item_id.clone());
                }
                None => {
                    missing.insert(entry.item_id.clone());
                }
            }
        }
        // Legacy receipts default to enabled even for installers that never had an integration.
        if !plain.is_empty() {
            let sections = self
                .recorded_profile_sections(os_id, SysProfilePhase::for_os(os_id))
                .await?;
            missing.extend(plain.intersection(&sections).cloned());
        }
        if !missing.is_empty() {
            bail!(
                "cannot rebuild enabled Sys integrations {missing:?}. Restore their preset definitions before refreshing the profile."
            );
        }
        Ok(enabled)
    }
}

async fn read_base_profile(
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    phase: SysProfilePhase,
) -> Result<Vec<u8>> {
    let ext = if os_id == "windows" { "ps1" } else { "sh" };
    let relative = Path::new("sys")
        .join(os_id)
        .join("profile")
        .join(format!("base.{}.{ext}", phase.as_str()));
    let path = config.preset_path(&relative);
    if let Some(bytes) = config.preset_bytes(&relative) {
        if !super::has_code(&bytes) {
            return Ok(Vec::new());
        }
        require_external_code_permission(config, &path, "base profile")?;
        return Ok(bytes);
    }
    Ok(Vec::new())
}

async fn render_integration(
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    item_id: &str,
    integration: &SysShellIntegration,
    shell: SysShellKind,
) -> Result<String> {
    let executable = integration.has_executable_code();
    if executable
        && (config.is_external_presets || config.active_presets_overlay_dir().is_some())
        && !config.external_code_trusted
    {
        return Err(external_profile_code_error(config, item_id, integration));
    }

    let body = if let Some(fragment) = &integration.fragment {
        let relative = Path::new("sys").join(os_id).join(fragment);
        let path = config.preset_path(&relative);
        let bytes = config
            .preset_bytes(&relative)
            .with_context(|| format!("sys profile fragment is missing: {}", path.display()))?;
        require_external_code_permission(config, &path, "profile fragment")?;
        String::from_utf8(bytes).with_context(|| {
            format!("sys profile fragment `{}` is not UTF-8", relative.display())
        })?
    } else {
        match shell {
            SysShellKind::Bash | SysShellKind::Zsh => render_posix(integration, shell)?,
            SysShellKind::Powershell => render_powershell(integration)?,
        }
    };
    Ok(guard_body(body, integration, shell))
}

fn external_profile_code_error(
    config: &SysProfileRuntimeConfig,
    item_id: &str,
    integration: &SysShellIntegration,
) -> anyhow::Error {
    let code_kind = if !integration.eval_argv.is_empty() {
        "eval"
    } else if integration.source.is_some() {
        "source"
    } else {
        "fragment"
    };
    external_code_permission_error(
        config,
        &format!("executable sys profile code for `{item_id}` (`{code_kind}`)"),
        None,
    )
}

fn render_posix(integration: &SysShellIntegration, shell: SysShellKind) -> Result<String> {
    if let Some(path) = &integration.path {
        let expr = posix_path_expr(path)?;
        return Ok(format!(
            "case \":$PATH:\" in\n  *:{expr}:*) ;;\n  *) export PATH={expr}:\"$PATH\" ;;\nesac\n"
        ));
    }
    if !integration.env.is_empty() {
        return integration
            .env
            .iter()
            .map(|(key, value)| Ok(format!("export {key}={}\n", posix_value(value)?)))
            .collect::<Result<String>>();
    }
    if !integration.eval_argv.is_empty() {
        let shell_name = shell.as_str();
        let argv = integration
            .eval_argv
            .iter()
            .map(|arg| posix_quote(&arg.replace("{shell}", shell_name)))
            .collect::<Vec<_>>()
            .join(" ");
        return Ok(format!("eval \"$({argv})\"\n"));
    }
    if let Some(source) = &integration.source {
        let source = posix_value(source)?;
        return Ok(format!(
            "if [[ -f {source} ]]; then\n  source {source}\nfi\n"
        ));
    }
    if !integration.aliases.is_empty() {
        return Ok(integration
            .aliases
            .iter()
            .map(|(name, value)| format!("alias {name}={}\n", posix_quote(value)))
            .collect());
    }
    bail!("empty POSIX sys shell integration")
}

fn render_powershell(integration: &SysShellIntegration) -> Result<String> {
    if let Some(path) = &integration.path {
        let value = powershell_value(path);
        return Ok(format!(
            "$shineSysPath = {value}\nif (-not (($env:PATH -split ';') -contains $shineSysPath)) {{\n    $env:PATH = \"$shineSysPath;$env:PATH\"\n}}\n"
        ));
    }
    if !integration.env.is_empty() {
        return Ok(integration
            .env
            .iter()
            .map(|(key, value)| format!("$env:{key} = {}\n", powershell_value(value)))
            .collect());
    }
    if !integration.eval_argv.is_empty() {
        let argv = integration
            .eval_argv
            .iter()
            .map(|arg| powershell_quote(&arg.replace("{shell}", "pwsh")))
            .collect::<Vec<_>>();
        let (program, args) = argv
            .split_first()
            .context("profile eval requires a program")?;
        return Ok(format!(
            "Invoke-Expression ((& {program} {}) | Out-String)\n",
            args.join(" ")
        ));
    }
    if let Some(source) = &integration.source {
        let source = powershell_value(source);
        return Ok(format!(
            "$shineSysSource = {source}\nif (Test-Path -LiteralPath $shineSysSource) {{ . $shineSysSource }}\n"
        ));
    }
    if !integration.aliases.is_empty() {
        bail!("PowerShell aliases with arguments require an item-owned fragment");
    }
    bail!("empty PowerShell sys shell integration")
}

fn guard_body(mut body: String, integration: &SysShellIntegration, shell: SysShellKind) -> String {
    let Some(command) = integration.when_command.as_deref() else {
        return body;
    };
    if integration.fragment.is_some() {
        // Indentation changes multiline literals and can hide here-doc or here-string terminators.
        if !body.ends_with('\n') {
            body.push('\n');
        }
        // Bash requires a command even when the fragment contains only comments.
        if shell != SysShellKind::Powershell
            && body.lines().all(|line| {
                let line = line.trim_start_matches([' ', '\t']);
                line.is_empty() || line.starts_with('#')
            })
        {
            body.push_str("  :\n");
        }
    } else {
        let prefix = match shell {
            SysShellKind::Bash | SysShellKind::Zsh => "  ",
            SysShellKind::Powershell => "    ",
        };
        body = indent(&body, prefix);
    }
    match shell {
        SysShellKind::Bash | SysShellKind::Zsh => format!(
            "if command -v {} >/dev/null 2>&1; then\n{body}fi\n",
            posix_quote(command),
        ),
        SysShellKind::Powershell => format!(
            "if (Get-Command {} -ErrorAction SilentlyContinue) {{\n{body}}}\n",
            powershell_quote(command),
        ),
    }
}

fn append_section(target: &mut Vec<u8>, item_id: &str, rendered: &str) {
    if !target.is_empty() && !target.ends_with(b"\n") {
        target.push(b'\n');
    }
    if !target.is_empty() {
        target.push(b'\n');
    }
    target.extend_from_slice(format!("{SECTION_PREFIX}{item_id}\n").as_bytes());
    target.extend_from_slice(rendered.as_bytes());
    if !target.ends_with(b"\n") {
        target.push(b'\n');
    }
}

fn posix_value(value: &str) -> Result<String> {
    if value == "$HOME" {
        return Ok("\"$HOME\"".to_string());
    }
    if let Some(suffix) = value.strip_prefix("$HOME/") {
        if suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'))
        {
            return Ok(format!("\"$HOME/{suffix}\""));
        }
        bail!("unsafe characters in $HOME-relative profile value");
    }
    Ok(posix_quote(value))
}

fn posix_path_expr(value: &str) -> Result<String> {
    posix_value(value)
}

fn powershell_value(value: &str) -> String {
    if value == "$HOME" {
        "$HOME".to_string()
    } else if let Some(suffix) = value.strip_prefix("$HOME/") {
        format!("(Join-Path $HOME {})", powershell_quote(suffix))
    } else {
        powershell_quote(value)
    }
}

fn indent(value: &str, prefix: &str) -> String {
    value
        .lines()
        .map(|line| format!("{prefix}{line}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn integration() -> SysShellIntegration {
        SysShellIntegration {
            shells: vec![SysShellKind::Bash, SysShellKind::Zsh],
            phase: SysProfilePhase::Post,
            priority: 0,
            when_command: Some("mise".to_string()),
            path: None,
            env: BTreeMap::new(),
            eval_argv: vec![
                "mise".to_string(),
                "activate".to_string(),
                "{shell}".to_string(),
            ],
            source: None,
            aliases: BTreeMap::new(),
            fragment: None,
        }
    }

    async fn render(shell: SysShellKind, command: Option<&str>, fragment: Option<&str>) -> String {
        let mut item = integration();
        item.shells = vec![shell];
        item.when_command = command.map(str::to_owned);
        let mut snapshot =
            crate::runtime::PresetSnapshot::builder(crate::runtime::PresetSourceKind::Embedded);
        let os = if shell == SysShellKind::Powershell {
            "windows"
        } else {
            "ubuntu"
        };
        if let Some(body) = fragment {
            item.eval_argv.clear();
            item.fragment = Some("profile/tool".into());
            snapshot = snapshot.file(format!("sys/{os}/profile/tool"), body.as_bytes().to_vec());
        }
        let config = SysProfileRuntimeConfig {
            home_dir: "home".into(),
            presets_dir: "presets".into(),
            overlay_dir: None,
            is_external_presets: false,
            external_code_trusted: false,
            snapshot: snapshot.build(),
        };
        render_integration(&config, os, "tool", &item, shell)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn guarded_eval_keeps_generated_indentation() {
        assert_eq!(
            render(SysShellKind::Zsh, Some("mise"), None).await,
            "if command -v 'mise' >/dev/null 2>&1; then\n  eval \"$('mise' 'activate' 'zsh')\"\nfi\n"
        );
        assert_eq!(
            render(SysShellKind::Powershell, Some("mise"), None).await,
            "if (Get-Command 'mise' -ErrorAction SilentlyContinue) {\n    Invoke-Expression ((& 'mise' 'activate' 'pwsh') | Out-String)\n}\n"
        );
    }

    #[tokio::test]
    async fn guarded_fragment_preserves_powershell_here_string() {
        let body = "$text = @'\nfirst\n\n\tsecond\n'@";
        let shell = SysShellKind::Powershell;
        assert_eq!(render(shell, None, Some(body)).await, body);
        let guarded = render(shell, Some("Write-Output"), Some(body)).await;
        assert_eq!(
            guarded,
            format!(
                "if (Get-Command 'Write-Output' -ErrorAction SilentlyContinue) {{\n{body}\n}}\n"
            )
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn guarded_fragments_preserve_posix_syntax_values_and_command_checks() {
        let body = "cat <<'END'\n  first\n\n\tsecond\nEND\nprintf '%s' 'third\nfourth'";
        for shell in [SysShellKind::Bash, SysShellKind::Zsh] {
            let guarded = render(shell, Some("printf"), Some(body)).await;
            assert_eq!(
                guarded,
                format!("if command -v 'printf' >/dev/null 2>&1; then\n{body}\nfi\n")
            );
            assert_eq!(guarded, render(shell, Some("printf"), Some(body)).await);
            let skipped = render(shell, Some("shine_absent_command"), Some("exit 42")).await;
            let empty = render(shell, Some("printf"), Some("")).await;
            let comment = render(shell, Some("printf"), Some("  # comment\n\t# another")).await;
            let script = format!("{empty}{comment}{skipped}{guarded}\nprintf ' done'");
            let output = match std::process::Command::new(shell.as_str())
                .args(["-f", "-c", &script])
                .env_remove("BASH_ENV")
                .output()
            {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                result => result.unwrap(),
            };
            assert!(output.status.success(), "{shell:?}: {output:?}");
            assert_eq!(
                output.stdout, b"  first\n\n\tsecond\nthird\nfourth done",
                "{shell:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn path_integrations_are_literal_and_idempotent_in_posix_shells() {
        use std::process::Command;

        for shell in ["bash", "zsh"] {
            let Some(executable) =
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .map(|dir| dir.join(shell))
                    .find(|path| path.is_file())
            else {
                continue;
            };
            let executable = std::fs::canonicalize(executable).unwrap();
            match Command::new(shell).arg("--version").output() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                result => assert!(result.unwrap().status.success()),
            }
            for path in ["/opt/tool/bin", "/opt/tool a'b[1]*?/bin", "$HOME/.tool/bin"] {
                let home = "/tmp/profile home[1]*?'\"";
                let target = path.replace("$HOME", home);
                let mut integration = integration();
                integration.eval_argv.clear();
                integration.path = Some(path.into());
                let kind = if shell == "bash" {
                    SysShellKind::Bash
                } else {
                    SysShellKind::Zsh
                };
                let rendered = render_posix(&integration, kind).unwrap();
                for initial in [
                    "/usr/bin:/bin".to_owned(),
                    format!("{target}:/usr/bin"),
                    format!("/usr/bin:{target}:/bin"),
                    format!("/usr/bin:{target}"),
                ] {
                    let expected = if initial.split(':').any(|entry| entry == target) {
                        initial.clone()
                    } else {
                        format!("{target}:{initial}")
                    };
                    let output = Command::new(&executable)
                        .args([
                            "-f",
                            "-c",
                            &format!("{rendered}\n{rendered}\nprintf '%s' \"$PATH\""),
                        ])
                        .env("HOME", home)
                        .env("PATH", &initial)
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "{shell}: {output:?}");
                    assert_eq!(
                        String::from_utf8(output.stdout).unwrap(),
                        expected,
                        "{shell}: {path}"
                    );
                }
            }
        }
    }

    #[test]
    fn sections_are_byte_deterministic() {
        let mut first = b"base\n".to_vec();
        append_section(&mut first, "mise", "eval mise\n");
        let mut second = b"base\n".to_vec();
        append_section(&mut second, "mise", "eval mise\n");
        assert_eq!(first, second);
        assert_eq!(
            String::from_utf8(first).unwrap(),
            "base\n\n# shine sys/mise\neval mise\n"
        );
    }

    #[tokio::test]
    async fn overlay_permission_error_identifies_cause_and_global_config() {
        let dir =
            std::env::temp_dir().join(format!("shine-profile-permission-{}", uuid::Uuid::new_v4()));
        let overlay = dir.join("overlay");
        let config = SysProfileRuntimeConfig {
            home_dir: dir.clone(),
            presets_dir: dir.join("presets"),
            overlay_dir: Some(overlay.clone()),
            is_external_presets: false,
            external_code_trusted: false,
            snapshot: crate::runtime::PresetSnapshot::builder(
                crate::runtime::PresetSourceKind::Embedded,
            )
            .build(),
        };

        let error = render_integration(
            &config,
            "ubuntu",
            "atuin",
            &integration(),
            SysShellKind::Zsh,
        )
        .await
        .unwrap_err();
        let message = error.to_string();

        assert!(message.contains(
            "executable sys profile code for `atuin` (`eval`) is blocked because a preset overlay is active"
        ));
        assert!(message.contains(&format!("Preset overlay: {}", overlay.display())));
        assert!(message.contains("shine trust grant sys/<item>"));
        assert!(message.contains("Keep external sys code blocked:"));
    }
}
