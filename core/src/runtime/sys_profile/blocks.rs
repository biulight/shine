use crate::install::eol_eq;
use crate::runtime::{ShellProfileBlockPosition, SysProfilePhase};
use anyhow::Result;

#[cfg(test)]
pub(crate) fn desired_sys_profile_content(
    content: &str,
    os_id: &str,
    shell_name: Option<&str>,
    install: bool,
) -> Result<String> {
    desired_phases(content, os_id, shell_name, [install; 2])
}

pub(super) fn desired_phases(
    content: &str,
    os_id: &str,
    shell_name: Option<&str>,
    phases: [bool; 2],
) -> Result<String> {
    let (bom, text) = content
        .strip_prefix('\u{feff}')
        .map_or(("", content), |text| ("\u{feff}", text));
    let owned = sys_block_ranges(text, os_id)?;
    if os_id == "macos" {
        anyhow::ensure!(
            !owned
                .iter()
                .any(|r| text[r.clone()].starts_with(LOGIN_SENTINEL.0)),
            "unexpected macOS login block in interactive profile"
        );
    }
    let bom = if owned
        .iter()
        .any(|r| text[r.clone()].starts_with('\u{feff}'))
    {
        "\u{feff}"
    } else {
        bom
    };
    let mut next = without_sys_blocks(text, owned);
    for (enabled, phase, position) in [
        (
            phases[0],
            SysProfilePhase::Pre,
            ShellProfileBlockPosition::Start,
        ),
        (
            phases[1],
            SysProfilePhase::Post,
            ShellProfileBlockPosition::End,
        ),
    ] {
        if enabled {
            let block = sys_shell_profile_block(os_id, phase, shell_name);
            next = insert_shell_profile_block(&next, &block, position);
        }
    }
    if eol_eq(next.as_bytes(), text.as_bytes()) {
        return Ok(content.to_owned());
    }
    Ok(format!("{bom}{next}"))
}

const LOGIN_SENTINEL: (&str, &str) = (
    "# >>> shine macos sys login >>>",
    "# <<< shine macos sys login <<<",
);

pub(super) fn has_login_marker(bytes: &[u8]) -> bool {
    bytes.split(|b| *b == b'\n').any(|line| {
        let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        line == LOGIN_SENTINEL.0.as_bytes() || line == LOGIN_SENTINEL.1.as_bytes()
    })
}

/// Login runs after personal setup so an existing environment takes precedence.
pub(super) fn desired_login_content(content: &str, install: bool) -> Result<String> {
    let (bom, text) = content
        .strip_prefix('\u{feff}')
        .map_or(("", content), |s| ("\u{feff}", s));
    let ranges = sys_block_ranges(text, "macos")?;
    let block = sys_shell_profile_block("macos", SysProfilePhase::Login, None);
    if let Some(range) = ranges.first() {
        anyhow::ensure!(
            ranges.len() == 1
                && eol_eq(
                    text[range.clone()]
                        .trim_end_matches(['\r', '\n'])
                        .as_bytes(),
                    block.trim_end().as_bytes()
                ),
            "unexpected or modified Sys loader in .zprofile"
        );
        if install && text[range.end..].trim().is_empty() {
            return Ok(content.to_owned());
        }
    }
    let mut updated = without_sys_blocks(text, ranges);
    if install {
        append_login_block(&mut updated, &block);
    }
    Ok(format!("{bom}{updated}"))
}

fn append_login_block(text: &mut String, block: &str) {
    *text = insert_shell_profile_block(text, block, ShellProfileBlockPosition::End);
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
    let markers = std::iter::once(legacy_sys_sentinel(os_id))
        .chain(SysProfilePhase::for_os(os_id).map(|phase| sys_sentinel(os_id, phase)))
        .collect::<Vec<_>>();
    let mut open = None;
    let mut seen = vec![false; markers.len()];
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

pub(super) fn owned_text(content: &str, os: &str) -> Result<String> {
    Ok(ordered_block_identity(
        content,
        &sys_block_ranges(content, os)?,
    ))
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
                [SysProfilePhase::Pre, SysProfilePhase::Post]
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
    let current_blocks = sys_block_ranges(text, os_id)?;
    let blocks = sys_block_ranges(previous, os_id)?;
    // Login loaders have no blank separator. Every surrounding LF belongs to the user.
    let login = os_id == "macos"
        && (has_login_marker(text.as_bytes()) || has_login_marker(previous.as_bytes()));
    let mut restored = without_sys_blocks(text, current_blocks);
    for (index, range) in blocks.iter().enumerate() {
        let block = &previous[range.clone()];
        if login {
            append_login_block(&mut restored, block);
            continue;
        }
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

// Separators are personal bytes. A loader owns only its complete marker lines and body.
fn without_sys_blocks(content: &str, blocks: Vec<std::ops::Range<usize>>) -> String {
    let mut result = content.to_owned();
    for range in blocks.into_iter().rev() {
        result.replace_range(range, "");
    }
    result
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
        (_, SysProfilePhase::Login) => LOGIN_SENTINEL,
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
    let expected = SysProfilePhase::for_os(os_id)
        .map(|phase| sys_shell_profile_block(os_id, phase, shell_name))
        .collect::<Vec<_>>();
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
    Ok(Some(without_sys_blocks(content, ranges)))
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
    let crlf = content
        .split_inclusive('\n')
        .next()
        .is_some_and(|l| l.ends_with("\r\n"));
    let block = if crlf {
        desired_block.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        desired_block.to_owned()
    };
    match position {
        ShellProfileBlockPosition::Start => format!("{block}{content}"),
        ShellProfileBlockPosition::End => {
            let sep = if content.is_empty() || content.ends_with('\n') {
                ""
            } else if crlf {
                "\r\n"
            } else {
                "\n"
            };
            format!("{content}{sep}{block}")
        }
    }
}

fn extract_sentinel_block<'a>(content: &'a str, sentinel: (&str, &str)) -> Option<&'a str> {
    crate::sentinel::extract_block_with_newline(content, &to_shared_sentinel(sentinel))
}

#[cfg(test)]
mod tests {
    use super::super::{files::publish_startup_changes, planned_sys_profile_block_changes};
    use super::*;
    use crate::runtime::{RealHost, ShellType};
    use std::path::Path;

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
            (Start, "rest", "BLOCK\nrest"),
            (Start, "", "BLOCK\n"),
            (End, "rest\n", "rest\nBLOCK\n"),
            (End, "rest", "rest\nBLOCK\n"),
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
            format!("\u{feff}{pre}personal\n{post}")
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

    async fn apply_startup_changes(home: &Path, shell: ShellType, os: &str) -> Result<bool> {
        let changes = planned_sys_profile_block_changes(
            &RealHost,
            home,
            shell,
            os,
            super::super::LoginProfile::Inactive,
            [true; 2],
        )
        .await?;
        publish_startup_changes(&RealHost, changes).await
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
    fn login_loader_only_reconciles_exact_blocks_and_preserves_personal_bytes() {
        let personal = "echo '# >>> shine macos sys login >>>'\r\n";
        let login = desired_login_content("", true)
            .unwrap()
            .replace('\n', "\r\n");
        let installed = format!("{personal}{login}");
        assert_eq!(desired_login_content(&installed, true).unwrap(), installed);
        assert_eq!(desired_login_content(&installed, false).unwrap(), personal);
        let edited = installed.replace("source ", "echo ");
        for invalid in [
            edited,
            login.repeat(2),
            LOGIN_SENTINEL.0.to_string(),
            sys_shell_profile_block("macos", SysProfilePhase::Pre, None),
        ] {
            assert!(desired_login_content(&invalid, true).is_err());
            assert!(desired_login_content(&invalid, false).is_err());
        }
        assert!(desired_sys_profile_content(&installed, "macos", None, true).is_err());
    }

    #[test]
    fn detach_rejects_a_partially_edited_pair() {
        let pre = sys_shell_profile_block("macos", SysProfilePhase::Pre, None)
            .replace("source ", "echo ");
        let post = sys_shell_profile_block("macos", SysProfilePhase::Post, None);
        assert!(detach_sys_loader(&format!("{pre}personal\n{post}"), "macos", None).is_err());
    }

    #[test]
    fn repeated_phase_cycles_preserve_personal_lines() {
        for phases in [[true, true], [true, false], [false, true]] {
            for original in ["personal\n", "personal\r\n", "\u{feff}\r\npersonal\r\n\r\n"] {
                let mut text = original.to_string();
                for _ in 0..3 {
                    text = desired_phases(&text, "macos", None, phases).unwrap();
                    if original.contains('\r') {
                        assert!(!text.replace("\r\n", "").contains('\n'));
                    }
                    text = detach_sys_loader(&text, "macos", None).unwrap().unwrap();
                    assert_eq!(text, original);
                }
            }
        }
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
        let bashrc = dir.join(".bashrc");
        for previous in [None, Some(""), Some("\n  \r\n")] {
            if let Some(text) = previous {
                tokio::fs::write(&bashrc, text).await.unwrap();
            }
            let changes = planned_sys_profile_block_changes(
                &RealHost,
                &dir,
                ShellType::Zsh,
                "ubuntu",
                super::super::LoginProfile::Inactive,
                [true; 2],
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
        let loader = sys_shell_profile_block("ubuntu", SysProfilePhase::Pre, Some("bash"));
        tokio::fs::write(&path, format!("\n\npersonal\n\n{loader}\n"))
            .await
            .unwrap();
        assert!(
            apply_startup_changes(&dir, ShellType::Zsh, "ubuntu")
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
        let loader = sys_shell_profile_block("ubuntu", SysProfilePhase::Pre, Some("bash"))
            .replace('\n', "\r\n");
        let input = format!("\u{feff}before\r\n{loader}after\r\n");
        tokio::fs::write(&path, input).await.unwrap();
        assert!(
            apply_startup_changes(&dir, ShellType::Zsh, "ubuntu")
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
                apply_startup_changes(&dir, ShellType::Bash, "ubuntu")
                    .await
                    .is_err()
            );
            assert!(
                apply_startup_changes(&dir, ShellType::Zsh, "ubuntu")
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
        let path = dir.join(".bashrc");
        let apply = || apply_startup_changes(&dir, ShellType::Bash, "ubuntu");
        assert!(apply().await.unwrap());
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(
            content.find("shine ubuntu sys pre").unwrap()
                < content.find("shine ubuntu sys post").unwrap()
        );

        assert!(!apply().await.unwrap());
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), content);

        // Simulate a Windows editor re-saving the same blocks with CRLF.
        let crlf = content.replace('\n', "\r\n");
        tokio::fs::write(&path, &crlf).await.unwrap();
        assert!(!apply().await.unwrap());
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), crlf);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn update_sys_shell_profile_blocks_preserves_leading_bom() {
        let dir = make_temp_dir("shine-sys-profile").await;
        let path = dir.join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1");
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&path, "\u{feff}# existing content\n")
            .await
            .unwrap();

        apply_startup_changes(&dir, ShellType::PowerShell, "windows")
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
        let path = dir.join(".bashrc");
        let (legacy_start, legacy_end) = legacy_sys_sentinel("ubuntu");
        tokio::fs::write(&path, format!("{legacy_start}\nold body\n{legacy_end}\n"))
            .await
            .unwrap();

        let updated = apply_startup_changes(&dir, ShellType::Bash, "ubuntu")
            .await
            .unwrap();

        assert!(updated);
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
