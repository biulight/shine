use anyhow::{Context, Result};
use std::path::Path;

use crate::install::eol_eq;
use crate::runtime::{
    FileSystemHost, SYS_PROFILE_PHASES, ShellProfileBlockPosition, ShellType, SysProfilePhase,
};

use super::{SysProfileRuntimeConfig, SysShellProfileUpdate};

pub(super) async fn update_sys_shell_profiles(
    host: &impl FileSystemHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    sys_shell: &str,
) -> Result<SysShellProfileUpdate> {
    match os_id {
        "macos" => update_macos_shell_profile(host, config, os_id).await,
        "ubuntu" | "arch" => update_linux_shell_profile(host, config, os_id, sys_shell).await,
        "windows" => update_windows_shell_profile(host, config, os_id).await,
        _ => Ok(SysShellProfileUpdate {
            updated: false,
            unsupported_shell: true,
            detail: format!("unsupported OS for sys profile: {os_id}"),
        }),
    }
}

async fn update_macos_shell_profile(
    host: &impl FileSystemHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
) -> Result<SysShellProfileUpdate> {
    let path = config.home_dir.join(".zshrc");
    let updated = update_sys_shell_profile_blocks_with_host(host, &path, os_id, None).await?;
    Ok(SysShellProfileUpdate {
        updated,
        unsupported_shell: false,
        detail: format!("~/.zshrc -> {}", sys_loader_display(os_id)),
    })
}

async fn update_linux_shell_profile(
    host: &impl FileSystemHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    sys_shell: &str,
) -> Result<SysShellProfileUpdate> {
    match config.shell_type {
        ShellType::Bash => {
            let mut updated = update_sys_shell_profile_blocks_with_host(
                host,
                &config.home_dir.join(".bashrc"),
                os_id,
                Some("bash"),
            )
            .await?;
            updated |=
                remove_sys_shell_profile_blocks(host, &config.home_dir.join(".zshrc"), os_id)
                    .await?;
            Ok(SysShellProfileUpdate {
                updated,
                unsupported_shell: false,
                detail: format!("~/.bashrc -> {}", sys_loader_display(os_id)),
            })
        }
        ShellType::Zsh => {
            let mut updated = update_sys_shell_profile_blocks_with_host(
                host,
                &config.home_dir.join(".zshrc"),
                os_id,
                Some("zsh"),
            )
            .await?;
            updated |=
                remove_sys_shell_profile_blocks(host, &config.home_dir.join(".bashrc"), os_id)
                    .await?;
            Ok(SysShellProfileUpdate {
                updated,
                unsupported_shell: false,
                detail: format!("~/.zshrc -> {}", sys_loader_display(os_id)),
            })
        }
        _ => Ok(SysShellProfileUpdate {
            updated: false,
            unsupported_shell: true,
            detail: format!("unsupported shell for sys profile: {sys_shell}"),
        }),
    }
}

async fn update_windows_shell_profile(
    host: &impl FileSystemHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
) -> Result<SysShellProfileUpdate> {
    let mut updated = false;
    for path in [
        config
            .home_dir
            .join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1"),
        config
            .home_dir
            .join("Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1"),
    ] {
        updated |= update_sys_shell_profile_blocks_with_host(host, &path, os_id, None).await?;
    }
    Ok(SysShellProfileUpdate {
        updated,
        unsupported_shell: false,
        detail: "PowerShell profiles".to_string(),
    })
}

async fn update_sys_shell_profile_blocks_with_host(
    host: &impl FileSystemHost,
    path: &Path,
    os_id: &str,
    shell_name: Option<&str>,
) -> Result<bool> {
    if let Some(parent) = path.parent() {
        host.create_dir_all(parent)
            .await
            .map_err(|error| error.into_anyhow("creating sys shell profile directory"))?;
    }

    let content = match host.read(path).await {
        Ok(bytes) => {
            String::from_utf8(bytes).with_context(|| format!("{} is not UTF-8", path.display()))?
        }
        Err(error) if error.is_not_found() => String::new(),
        Err(error) => return Err(error.into_anyhow("reading sys shell profile")),
    };
    let updated = desired_sys_profile_content(&content, os_id, shell_name, true)?;
    if updated == content {
        return Ok(false);
    }

    super::reconcile::write_if_changed(host, path, updated.as_bytes()).await?;
    Ok(true)
}

pub(crate) fn desired_sys_profile_content(
    content: &str,
    os_id: &str,
    shell_name: Option<&str>,
    install: bool,
) -> Result<String> {
    let (bom, text) = content
        .strip_prefix('\u{feff}')
        .map_or(("", content), |text| ("\u{feff}", text));
    let owned = sys_block_ranges(text, os_id)?;
    if !install {
        return Ok(format!("{bom}{}", without_sys_blocks(text, owned, false)));
    }
    let pre_block = sys_shell_profile_block(os_id, SysProfilePhase::Pre, shell_name);
    let post_block = sys_shell_profile_block(os_id, SysProfilePhase::Post, shell_name);
    let block_matches = |actual: &str, expected: &str| {
        eol_eq(
            actual
                .trim_start_matches('\u{feff}')
                .trim_end_matches(['\r', '\n'])
                .as_bytes(),
            expected.trim_end_matches(['\r', '\n']).as_bytes(),
        )
    };
    if let [pre, post] = owned.as_slice()
        && block_matches(&text[pre.clone()], &pre_block)
        && block_matches(&text[post.clone()], &post_block)
    {
        // Preserve the exact loader bytes (including CRLF) while moving only a
        // misplaced loader. Move post first so the original pre range stays valid.
        let mut updated = text.to_owned();
        if !text[post.end..].trim().is_empty() {
            let block = &text[post.clone()];
            let newline = if block.contains("\r\n") { "\r\n" } else { "\n" };
            updated.replace_range(post.clone(), "");
            if !updated.ends_with('\n') {
                updated.push_str(newline);
            }
            updated.push_str(newline);
            updated.push_str(block);
        }
        if !text[..pre.start].trim().is_empty() {
            let block = &text[pre.clone()];
            let newline = if block.contains("\r\n") { "\r\n" } else { "\n" };
            updated.replace_range(pre.clone(), "");
            updated.insert_str(0, newline);
            updated.insert_str(0, block);
        }
        return Ok(format!("{bom}{updated}"));
    }
    let mut updated = without_sys_blocks(text, owned, true);
    updated = insert_shell_profile_block(&updated, &pre_block, ShellProfileBlockPosition::Start);
    updated = insert_shell_profile_block(&updated, &post_block, ShellProfileBlockPosition::End);
    updated.insert_str(0, bom);
    Ok(updated)
}

/// Keep a new Shell loader ahead of an existing trailing Sys post phase.
pub(in crate::runtime) fn trailing_sys_post_start(content: &str) -> Result<Option<usize>> {
    let last = content
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    for os in super::PROFILE_OSES {
        if last == sys_sentinel(os, SysProfilePhase::Post).1 {
            return Ok(sys_block_ranges(content, os)?
                .last()
                .map(|range| range.start));
        }
    }
    Ok(None)
}

// A partial or overlapping block has no safe removal boundary.
pub(crate) fn validate_sys_markers(content: &str, os_id: &str) -> Result<()> {
    sys_block_ranges(content, os_id).map(|_| ())
}

fn sys_block_ranges(content: &str, os_id: &str) -> Result<Vec<std::ops::Range<usize>>> {
    let markers = [
        legacy_sys_sentinel(os_id),
        sys_sentinel(os_id, SysProfilePhase::Pre),
        sys_sentinel(os_id, SysProfilePhase::Post),
    ];
    let mut open = None;
    let mut seen = [false; 3];
    let mut blocks = Vec::new();
    let mut offset = 0;
    for raw in content.split_inclusive('\n') {
        let line = raw.lines().next().unwrap_or_default();
        let normalized;
        let line = if line.contains('\u{feff}') {
            normalized = line.replace('\u{feff}', "");
            &normalized
        } else {
            line
        };
        for (index, &(start, end)) in markers.iter().enumerate() {
            if line == start {
                anyhow::ensure!(
                    open.is_none() && !seen[index],
                    "ambiguous Sys profile marker {start}"
                );
                seen[index] = true;
                open = Some((
                    end,
                    if offset == 0 {
                        raw.len() - raw.trim_start_matches('\u{feff}').len()
                    } else {
                        offset
                    },
                ));
            } else if line == end {
                let Some((expected, from)) = open.take() else {
                    anyhow::bail!("unmatched Sys profile marker {end}");
                };
                anyhow::ensure!(expected == end, "unmatched Sys profile marker {end}");
                blocks.push(from..offset + raw.len());
            }
        }
        offset += raw.len();
    }
    anyhow::ensure!(open.is_none(), "incomplete Sys profile block");
    Ok(blocks)
}

fn ordered_block_identity(content: &str, blocks: &[std::ops::Range<usize>]) -> String {
    blocks
        .iter()
        .map(|range| {
            // Existing ordered journals exclude a BOM prefix on an opening marker.
            content[range.clone()]
                .trim_start_matches('\u{feff}')
                .trim_end_matches(['\r', '\n'])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn sys_owned_blocks_hash(
    content: &str,
    os_id: &str,
    ordered: bool,
) -> Result<Option<u64>> {
    let blocks = sys_block_ranges(content, os_id)?;
    let identity = if ordered {
        ordered_block_identity(content, &blocks)
    } else {
        // Journals written before ordered identities used substring extraction in phase order.
        std::iter::once(legacy_sys_sentinel(os_id))
            .chain(
                SYS_PROFILE_PHASES
                    .into_iter()
                    .map(|phase| sys_sentinel(os_id, phase)),
            )
            .filter_map(|sentinel| extract_sentinel_block(content, sentinel))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok((!identity.is_empty()).then(|| crate::install::hash_content(identity.as_bytes())))
}

// Position-only journal entries bind the two edges separately from user bytes.
pub(crate) fn positioned_sys_blocks_hash(content: &str, os_id: &str) -> Result<Option<u64>> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let ranges = sys_block_ranges(content, os_id)?;
    let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
        return Ok(None);
    };
    let owned = ordered_block_identity(content, &ranges);
    let leading = !content[..first.start].trim().is_empty();
    let trailing = !content[last.end..].trim().is_empty();
    Ok(Some(crate::install::hash_content(&serde_json::to_vec(&(
        owned, leading, trailing,
    ))?)))
}

pub(crate) fn restore_sys_owned_blocks(
    current: &str,
    previous: &str,
    os_id: &str,
) -> Result<String> {
    let (bom, text) = current
        .strip_prefix('\u{feff}')
        .map_or(("", current), |text| ("\u{feff}", text));
    let mut restored = without_sys_blocks(text, sys_block_ranges(text, os_id)?, true);
    let blocks = sys_block_ranges(previous, os_id)?;
    for (index, range) in blocks.iter().enumerate() {
        let block = &previous[range.clone()];
        let first = index == 0
            && (blocks.len() > 1
                || block
                    .trim_start_matches('\u{feff}')
                    .starts_with(sys_sentinel(os_id, SysProfilePhase::Pre).0));
        let position = if first {
            ShellProfileBlockPosition::Start
        } else {
            ShellProfileBlockPosition::End
        };
        restored = insert_shell_profile_block(&restored, block, position);
    }
    restored.insert_str(0, bom);
    Ok(restored)
}

// insert_block separates the loader and adjacent commands by one blank line.
// When replacing loaders, consume at most that separator at the file edges.
fn without_sys_blocks(content: &str, blocks: Vec<std::ops::Range<usize>>, replace: bool) -> String {
    let mut result = content.to_owned();
    for mut range in blocks.into_iter().rev() {
        if replace && range.end == result.len() && result[..range.start].ends_with("\n\n") {
            range.start -= 1;
        }
        if replace && range.start == 0 && result[range.end..].starts_with('\n') {
            range.end += 1;
        }
        result.replace_range(range, "");
    }
    result
}

async fn remove_sys_shell_profile_blocks(
    host: &impl FileSystemHost,
    path: &Path,
    os_id: &str,
) -> Result<bool> {
    let bytes = match host.read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.is_not_found() => return Ok(false),
        Err(error) => return Err(error.into_anyhow("reading Sys shell profile")),
    };
    let content = String::from_utf8(bytes).context("Sys profile is not UTF-8")?;
    let updated = desired_sys_profile_content(&content, os_id, None, false)?;
    if updated == content {
        return Ok(false);
    }
    super::reconcile::write_if_changed(host, path, updated.as_bytes()).await?;
    Ok(true)
}

fn legacy_sys_sentinel(os_id: &str) -> (&'static str, &'static str) {
    match os_id {
        "macos" => ("# >>> shine macos sys >>>", "# <<< shine macos sys <<<"),
        "windows" => ("# >>> shine windows sys >>>", "# <<< shine windows sys <<<"),
        "arch" => ("# >>> shine arch sys >>>", "# <<< shine arch sys <<<"),
        _ => ("# >>> shine ubuntu sys >>>", "# <<< shine ubuntu sys <<<"),
    }
}

fn sys_sentinel(os_id: &str, phase: SysProfilePhase) -> (&'static str, &'static str) {
    match (os_id, phase) {
        ("macos", SysProfilePhase::Pre) => (
            "# >>> shine macos sys pre >>>",
            "# <<< shine macos sys pre <<<",
        ),
        ("macos", SysProfilePhase::Post) => (
            "# >>> shine macos sys post >>>",
            "# <<< shine macos sys post <<<",
        ),
        ("windows", SysProfilePhase::Pre) => (
            "# >>> shine windows sys pre >>>",
            "# <<< shine windows sys pre <<<",
        ),
        ("windows", SysProfilePhase::Post) => (
            "# >>> shine windows sys post >>>",
            "# <<< shine windows sys post <<<",
        ),
        ("arch", SysProfilePhase::Pre) => (
            "# >>> shine arch sys pre >>>",
            "# <<< shine arch sys pre <<<",
        ),
        ("arch", SysProfilePhase::Post) => (
            "# >>> shine arch sys post >>>",
            "# <<< shine arch sys post <<<",
        ),
        (_, SysProfilePhase::Pre) => (
            "# >>> shine ubuntu sys pre >>>",
            "# <<< shine ubuntu sys pre <<<",
        ),
        (_, SysProfilePhase::Post) => (
            "# >>> shine ubuntu sys post >>>",
            "# <<< shine ubuntu sys post <<<",
        ),
    }
}

/// Return the startup file without the exact loader blocks emitted by this version.
pub fn detach_sys_loader(
    content: &str,
    os_id: &str,
    shell_name: Option<&str>,
) -> Result<Option<String>> {
    let ranges = sys_block_ranges(content, os_id)?;
    if ranges.is_empty() {
        return Ok(None);
    }
    let expected =
        SYS_PROFILE_PHASES.map(|phase| sys_shell_profile_block(os_id, phase, shell_name));
    for range in &ranges {
        let block = content[range.clone()].trim_end_matches(['\r', '\n']);
        anyhow::ensure!(
            !block.starts_with(legacy_sys_sentinel(os_id).0),
            "legacy Sys loader needs manual review"
        );
        anyhow::ensure!(
            expected
                .iter()
                .any(|loader| eol_eq(block.as_bytes(), loader.trim_end_matches('\n').as_bytes())),
            "modified Sys loader"
        );
    }
    Ok(Some(without_sys_blocks(content, ranges, false)))
}

/// Keep modified phases intact even when a different phase is safe to detach.
pub fn detach_account_sys_loaders(content: &str, os: &str, shell: &str) -> Result<(String, bool)> {
    let mut ranges = sys_block_ranges(content, os)?;
    let total = ranges.len();
    ranges.retain(|range| {
        matches!(
            detach_sys_loader(&content[range.clone()], os, Some(shell)),
            Ok(Some(_))
        )
    });
    let retained = ranges.len() != total;
    Ok((without_sys_blocks(content, ranges, false), retained))
}

fn sys_shell_profile_block(
    os_id: &str,
    phase: SysProfilePhase,
    shell_name: Option<&str>,
) -> String {
    let (start, end) = sys_sentinel(os_id, phase);
    match os_id {
        "windows" => format!(
            r#"{start}
$shineWindowsSysProfile = Join-Path $HOME ".shine\profile\windows-sys.{phase}.ps1"
if (Test-Path -LiteralPath $shineWindowsSysProfile) {{
    . $shineWindowsSysProfile
}}
{end}
"#,
            phase = phase.as_str()
        ),
        "macos" => format!(
            r#"{start}
shine_macos_sys_profile="$HOME/.shine/profile/macos-sys.{phase}.sh"
if [[ -f "$shine_macos_sys_profile" ]]; then
  source "$shine_macos_sys_profile"
fi
{end}
"#,
            phase = phase.as_str()
        ),
        "arch" => format!(
            r#"{start}
shine_arch_sys_profile="$HOME/.shine/profile/arch-sys.{phase}.sh"
if [[ -f "$shine_arch_sys_profile" ]]; then
  source "$shine_arch_sys_profile"
fi
{end}
"#,
            phase = phase.as_str()
        ),
        _ => {
            let shell_name = shell_name.unwrap_or("bash");
            format!(
                r#"{start}
shine_ubuntu_sys_profile="$HOME/.shine/profile/ubuntu-sys.{phase}.sh"
if [[ -f "$shine_ubuntu_sys_profile" ]]; then
  SHINE_UBUNTU_SYS_SHELL="{shell_name}"
  source "$shine_ubuntu_sys_profile"
fi
{end}
"#,
                phase = phase.as_str()
            )
        }
    }
}

fn to_shared_sentinel<'a>(sentinel: (&'a str, &'a str)) -> crate::sentinel::Sentinel<'a> {
    crate::sentinel::Sentinel {
        start: sentinel.0,
        end: sentinel.1,
    }
}

fn insert_shell_profile_block(
    content: &str,
    desired_block: &str,
    position: ShellProfileBlockPosition,
) -> String {
    let at = match position {
        ShellProfileBlockPosition::Start => crate::sentinel::InsertAt::Start,
        ShellProfileBlockPosition::End => crate::sentinel::InsertAt::End,
    };
    crate::sentinel::insert_block(content, desired_block, at)
}

fn extract_sentinel_block<'a>(content: &'a str, sentinel: (&str, &str)) -> Option<&'a str> {
    crate::sentinel::extract_block_with_newline(content, &to_shared_sentinel(sentinel))
}

fn sys_loader_display(os_id: &str) -> String {
    format!(
        "~/.shine/profile/{os_id}-sys.{{pre,post}}.{}",
        if os_id == "windows" { "ps1" } else { "sh" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RealHost;

    async fn make_temp_dir(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("{label}-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&path).await.unwrap();
        path
    }

    const SENTINEL: (&str, &str) = ("START", "END");

    #[test]
    fn extract_sentinel_block_requires_both_markers() {
        for content in ["no markers here", "STARTonly, no end"] {
            assert_eq!(extract_sentinel_block(content, SENTINEL), None, "{content}");
        }
    }

    #[test]
    fn extract_sentinel_block_preserves_trailing_newline() {
        for (content, expected) in [
            ("pre\nSTART\nbody\nEND\npost", "START\nbody\nEND\n"),
            ("pre\nSTART\nbody\nEND", "START\nbody\nEND"),
        ] {
            assert_eq!(
                extract_sentinel_block(content, SENTINEL),
                Some(expected),
                "{content:?}"
            );
        }
    }

    #[test]
    fn inserting_profile_block_separates_it_from_existing_content() {
        use ShellProfileBlockPosition::{End, Start};
        for (position, existing, expected) in [
            (Start, "rest", "BLOCK\n\nrest"),
            (Start, "", "BLOCK\n"),
            (End, "rest\n", "rest\n\nBLOCK\n"),
            (End, "rest", "rest\n\nBLOCK\n"),
            (End, "", "BLOCK\n"),
        ] {
            assert_eq!(
                insert_shell_profile_block(existing, "BLOCK\n", position),
                expected,
                "{position:?} {existing:?}"
            );
        }
    }

    #[test]
    fn sys_profile_order_uses_complete_marker_lines_and_reads_legacy_identities() {
        let pre = sys_shell_profile_block("ubuntu", SysProfilePhase::Pre, Some("bash"));
        let post = sys_shell_profile_block("ubuntu", SysProfilePhase::Post, Some("bash"));
        let personal = format!(
            "echo '{}'\n",
            sys_sentinel("ubuntu", SysProfilePhase::Post).0
        );
        let correct = format!("{pre}{personal}{post}");
        assert_eq!(
            desired_sys_profile_content(&correct, "ubuntu", Some("bash"), true).unwrap(),
            correct
        );

        let forward = format!("{pre}{post}");
        let marked = format!("personal\n\u{feff}{pre}{post}");
        assert_eq!(
            sys_owned_blocks_hash(&marked, "ubuntu", true).unwrap(),
            sys_owned_blocks_hash(&forward, "ubuntu", true).unwrap()
        );
        assert_eq!(
            desired_sys_profile_content(&marked, "ubuntu", Some("bash"), true).unwrap(),
            format!("\u{feff}{pre}\npersonal\n{post}")
        );

        let reversed = format!("{post}{pre}");
        let legacy = Some(crate::install::hash_content(
            format!("{pre}\n{post}").as_bytes(),
        ));
        for content in [&forward, &reversed] {
            assert_eq!(
                sys_owned_blocks_hash(content, "ubuntu", false).unwrap(),
                legacy
            );
        }
        assert_ne!(
            sys_owned_blocks_hash(&forward, "ubuntu", true).unwrap(),
            sys_owned_blocks_hash(&reversed, "ubuntu", true).unwrap()
        );
    }

    fn profile_config(home: &Path, shell: ShellType) -> SysProfileRuntimeConfig {
        SysProfileRuntimeConfig {
            home_dir: home.to_path_buf(),
            presets_dir: home.join("presets"),
            overlay_dir: None,
            shell_type: shell,
            is_external_presets: false,
            external_code_trusted: false,
            snapshot: crate::runtime::PresetSnapshot::builder(
                crate::runtime::PresetSourceKind::Embedded,
            )
            .build(),
        }
    }

    #[test]
    fn sys_loader_detach_ignores_markers_in_personal_commands() {
        let quote = "printf '%s' '# >>> shine macos sys pre >>>' '# >>> shine macos sys >>>'\r\n";
        let block = sys_shell_profile_block("macos", SysProfilePhase::Pre, None);
        assert_eq!(detach_sys_loader(quote, "macos", None).unwrap(), None);
        assert_eq!(
            detach_sys_loader(&format!("{quote}{block}{quote}"), "macos", None)
                .unwrap()
                .unwrap(),
            quote.repeat(2)
        );
        assert!(detach_sys_loader(&format!("{block}{block}"), "macos", None).is_err());
    }

    #[test]
    fn account_cleanup_keeps_edited_phase_and_removes_intact_phase() {
        let pre = sys_shell_profile_block("macos", SysProfilePhase::Pre, None)
            .replace("source ", "echo ");
        let post = sys_shell_profile_block("macos", SysProfilePhase::Post, None);
        let personal = format!("{pre}user command\r\n");
        assert_eq!(
            detach_account_sys_loaders(&format!("{personal}{post}"), "macos", "zsh").unwrap(),
            (personal, true)
        );
    }

    #[test]
    fn arch_loader_detach_preserves_existing_ubuntu_loader() {
        let ubuntu =
            desired_sys_profile_content("# personal settings\n", "ubuntu", Some("bash"), true)
                .unwrap();
        let combined = desired_sys_profile_content(&ubuntu, "arch", Some("bash"), true).unwrap();
        let detached = detach_sys_loader(&combined, "arch", Some("bash"))
            .unwrap()
            .unwrap();
        assert_eq!(detached.trim(), ubuntu.trim());
        assert_eq!(
            desired_sys_profile_content(&ubuntu, "arch", None, false).unwrap(),
            ubuntu
        );
    }

    #[test]
    fn removing_absent_sys_loader_preserves_foreign_shell_bytes() {
        for os in ["ubuntu", "arch"] {
            for content in [
                "# personal settings\n",
                "\n\nexport EXAMPLE=1\n\n",
                "\u{feff}# personal\r\n",
            ] {
                assert_eq!(
                    desired_sys_profile_content(content, os, None, false).unwrap(),
                    content
                );
            }
        }
    }

    #[tokio::test]
    async fn switching_sys_shell_leaves_empty_unmanaged_startup_file_as_found() {
        let dir = make_temp_dir("shine-empty-startup").await;
        let config = profile_config(&dir, ShellType::Zsh);
        let bashrc = dir.join(".bashrc");
        for previous in [None, Some(""), Some("\n  \r\n")] {
            if let Some(text) = previous {
                tokio::fs::write(&bashrc, text).await.unwrap();
            }
            let changes = super::super::planned_sys_profile_block_changes(
                &RealHost,
                &config.home_dir,
                config.shell_type,
                "ubuntu",
            )
            .await
            .unwrap();
            assert!(
                changes
                    .iter()
                    .all(|change| change.file.destination != bashrc)
            );
            assert!(
                changes
                    .iter()
                    .any(|change| change.file.destination == dir.join(".zshrc"))
            );
            assert_eq!(
                tokio::fs::read_to_string(&bashrc).await.ok().as_deref(),
                previous
            );
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn removing_valid_sys_loader_keeps_surrounding_personal_blank_lines() {
        let dir = make_temp_dir("shine-inactive-shell").await;
        let path = dir.join(".bashrc");
        let (start, end) = sys_sentinel("ubuntu", SysProfilePhase::Pre);
        tokio::fs::write(&path, format!("\n\npersonal\n\n{start}\nloader\n{end}\n\n"))
            .await
            .unwrap();
        assert!(
            remove_sys_shell_profile_blocks(&RealHost, &path, "ubuntu")
                .await
                .unwrap()
        );
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"\n\npersonal\n\n\n");
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn sys_profile_keeps_personal_feff_on_enable_and_recovery() {
        for prefix in ["", "\u{feff}"] {
            let original = format!("{prefix}export EXAMPLE='a\u{feff}b'\r\n");
            let installed = desired_sys_profile_content(&original, "macos", None, true).unwrap();
            assert_eq!(installed.starts_with('\u{feff}'), !prefix.is_empty());
            assert!(installed.contains("export EXAMPLE='a\u{feff}b'\r\n"));
            let later = installed.replace("EXAMPLE=", "LATER=");
            let restored = restore_sys_owned_blocks(&later, &original, "macos").unwrap();
            assert!(restored.contains("LATER='a\u{feff}b'"));
            assert_eq!(restored.starts_with('\u{feff}'), !prefix.is_empty());
        }
    }

    #[tokio::test]
    async fn removing_inactive_sys_blocks_keeps_bytes_after_a_bom_marked_delimiter() {
        let dir = make_temp_dir("shine-inactive-shell-bom").await;
        let path = dir.join(".bashrc");
        let (start, end) = sys_sentinel("ubuntu", SysProfilePhase::Pre);
        let input = format!("\u{feff}before\r\n{start}\r\nloader\r\n\u{feff}{end}\r\nafter\r\n");
        tokio::fs::write(&path, input).await.unwrap();
        assert!(
            remove_sys_shell_profile_blocks(&RealHost, &path, "ubuntu")
                .await
                .unwrap()
        );
        assert_eq!(
            tokio::fs::read_to_string(&path).await.unwrap(),
            "\u{feff}before\r\nafter\r\n"
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn malformed_sys_profile_preserves_personal_commands() {
        let dir = make_temp_dir("shine-malformed-profile").await;
        let path = dir.join(".bashrc");
        let (start, end) = sys_sentinel("ubuntu", SysProfilePhase::Pre);
        for markers in [
            start.to_owned(),
            format!("{start}\n{start}\n{end}"),
            end.to_owned(),
        ] {
            let input = format!("before\n{markers}\npersonal command\n");
            tokio::fs::write(&path, &input).await.unwrap();
            assert!(
                update_sys_shell_profile_blocks_with_host(&RealHost, &path, "ubuntu", Some("bash"))
                    .await
                    .is_err()
            );
            assert!(
                remove_sys_shell_profile_blocks(&RealHost, &path, "ubuntu")
                    .await
                    .is_err()
            );
            assert_eq!(tokio::fs::read(&path).await.unwrap(), input.as_bytes());
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn bash_profile_inserts_ordered_blocks_and_preserves_lf_and_crlf_on_reapply() {
        let dir = make_temp_dir("shine-sys-profile").await;
        let config = profile_config(&dir, ShellType::Bash);
        let path = dir.join(".bashrc");
        let apply = || update_sys_shell_profiles(&RealHost, &config, "ubuntu", "bash");
        assert!(apply().await.unwrap().updated);
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(
            content.find("shine ubuntu sys pre").unwrap()
                < content.find("shine ubuntu sys post").unwrap()
        );

        assert!(!apply().await.unwrap().updated);
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), content);

        // Simulate a Windows editor re-saving the same blocks with CRLF.
        let crlf = content.replace('\n', "\r\n");
        tokio::fs::write(&path, &crlf).await.unwrap();
        assert!(!apply().await.unwrap().updated);
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), crlf);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn update_sys_shell_profile_blocks_preserves_leading_bom() {
        let dir = make_temp_dir("shine-sys-profile").await;
        let config = profile_config(&dir, ShellType::PowerShell);
        let path = dir.join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1");
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&path, "\u{feff}# existing content\n")
            .await
            .unwrap();

        update_sys_shell_profiles(&RealHost, &config, "windows", "powershell")
            .await
            .unwrap();

        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(
            content.starts_with('\u{feff}'),
            "BOM must be preserved at the start of the file"
        );
        assert_eq!(
            content.matches('\u{feff}').count(),
            1,
            "exactly one BOM must remain, not re-duplicated"
        );

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn update_sys_shell_profile_blocks_migrates_legacy_sentinel() {
        let dir = make_temp_dir("shine-sys-profile").await;
        let config = profile_config(&dir, ShellType::Bash);
        let path = dir.join(".bashrc");
        let (legacy_start, legacy_end) = legacy_sys_sentinel("ubuntu");
        tokio::fs::write(&path, format!("{legacy_start}\nold body\n{legacy_end}\n"))
            .await
            .unwrap();

        let updated = update_sys_shell_profiles(&RealHost, &config, "ubuntu", "bash")
            .await
            .unwrap();

        assert!(updated.updated);
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(
            !content.contains(legacy_start),
            "legacy sentinel must be removed"
        );
        assert!(content.contains("shine ubuntu sys pre"));
        assert!(content.contains("shine ubuntu sys post"));

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }
}
