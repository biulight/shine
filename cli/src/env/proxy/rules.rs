//! Patch only the selected proxy rule, retaining the user's TOML representation.
use crate::config::{
    CURRENT_RUNTIME_SCHEMA_VERSION, ConfigInput, EnvProxyRule, config_parse_error,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

pub(super) enum RuleEdit {
    Install(EnvProxyRule),
    Toggle { enabled: bool },
    ProjectToggle { enabled: bool, has_user: bool },
    Remove,
}

pub(super) async fn save_locked(
    target: &crate::config::env_write::ConfigTarget,
    path: &Path,
    command: &str,
    edit: RuleEdit,
) -> Result<()> {
    target.verify()?;
    let input = ConfigInput::capture(path).await?;
    if matches!(edit, RuleEdit::ProjectToggle { .. }) {
        let nearest = crate::config::find_project_config(&std::env::current_dir()?)?;
        anyhow::ensure!(
            input.contents.is_some() && nearest.is_some_and(|project| project.path == path),
            "project configuration changed; retry the command"
        );
    }
    let text = input.contents.as_deref().unwrap_or_default();
    let contents = render(text, command, edit, false)?;
    if contents == text {
        return Ok(());
    }
    #[cfg(windows)]
    if input.contents.is_some() {
        return target.replace_existing(contents.as_bytes()).await;
    }
    target.write(contents.into_bytes(), true).await
}

pub(super) fn render(
    text: &str,
    command: &str,
    edit: RuleEdit,
    new_global: bool,
) -> Result<String> {
    #[derive(Deserialize)]
    struct Rules {
        #[serde(default)]
        env_proxy: Vec<EnvProxyRule>,
    }
    let Rules { env_proxy } = toml::from_str(text)
        .map_err(config_parse_error)
        .context("parsing env proxy rules")?;
    let toggle = matches!(
        edit,
        RuleEdit::Toggle { .. } | RuleEdit::ProjectToggle { .. }
    );
    if toggle {
        EnvProxyRule::unique(&env_proxy, command)?;
    }
    anyhow::ensure!(
        !env_proxy
            .iter()
            .any(|rule| rule.matches_command(command, cfg!(windows)) && rule.command != command),
        "proxy command case differs from a stored rule; review the recorded spelling"
    );
    let mut matches = env_proxy
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.command == command)
        .map(|(index, _)| index);
    let first = matches.next();
    let original = first.map(|index| &env_proxy[index]);
    let desired = match edit {
        RuleEdit::Install(rule) => Some(rule),
        RuleEdit::ProjectToggle {
            enabled: true,
            has_user,
        } => {
            anyhow::ensure!(
                original.is_none(),
                "cannot enable a legacy project proxy rule; review the target and mapping before migration"
            );
            anyhow::ensure!(has_user, "{command} is not configured as an env proxy");
            return Ok(text.to_owned());
        }
        RuleEdit::ProjectToggle {
            enabled: false,
            has_user,
        } => {
            anyhow::ensure!(
                original.is_some() || has_user,
                "{command} is not configured as an env proxy"
            );
            // 2.x also honors this disabled entry. Never copy an authorization into the project.
            Some(EnvProxyRule {
                command: command.to_owned(),
                with: original.map(|rule| rule.with.clone()).unwrap_or_default(),
                enabled: false,
            })
        }
        RuleEdit::Toggle { enabled } => {
            let mut rule = original
                .with_context(|| format!("{command} is not configured as an env proxy"))?
                .clone();
            rule.enabled = enabled;
            Some(rule)
        }
        RuleEdit::Remove => None,
    };
    // Install replaces all rules for this command. Uninstall removes them all.
    // A toggle only changes the selected rule.
    let remove: Vec<_> = if toggle {
        Vec::new()
    } else {
        first
            .filter(|_| desired.is_none())
            .into_iter()
            .chain(matches)
            .collect()
    };
    if !new_global && remove.is_empty() && original == desired.as_ref() {
        return Ok(text.to_owned());
    }
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(config_parse_error)
        .context("parsing env proxy rules")?;
    if new_global {
        doc["schema_version"] = toml_edit::value(i64::from(CURRENT_RUNTIME_SCHEMA_VERSION));
    }
    let entries = doc
        .entry("env_proxy")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    for &index in remove.iter().rev() {
        if let Some(tables) = entries.as_array_of_tables_mut() {
            tables.remove(index);
        } else {
            remove_inline_rule(
                entries
                    .as_array_mut()
                    .context("expected inline proxy rules")?,
                index,
            );
        }
    }
    if let Some(rule) = desired {
        if let Some(index) = first {
            let table = entries[index]
                .as_table_like_mut()
                .context("expected proxy rule table")?;
            patch_rule(table, original, &rule);
        } else {
            let mut table = Table::new();
            patch_rule(&mut table, None, &rule);
            if let Some(tables) = entries.as_array_of_tables_mut() {
                tables.push(table);
            } else {
                append_inline_rule(
                    entries
                        .as_array_mut()
                        .context("expected inline proxy rules")?,
                    table,
                );
            }
        }
    } else if remove.len() == env_proxy.len() {
        doc.remove("env_proxy");
    }
    Ok(doc.to_string())
}

// In an inline array, toml_edit attaches a comment following a comma to the
// *next* value's prefix (or the array's trailing trivia for the last comma).
fn note_after_comma(trivia: &str) -> Option<(&str, &str)> {
    let (line, rest) = trivia.split_at(trivia.find('\n')? + 1);
    line.trim_start().starts_with('#').then_some((line, rest))
}

fn remove_inline_rule(array: &mut Array, index: usize) {
    let removed = array.remove(index);
    let prefix = removed
        .decor()
        .prefix()
        .and_then(|s| s.as_str())
        .unwrap_or("");
    let previous_note = note_after_comma(prefix).map(|(note, _)| note);
    // Drop the removed rule's same-line note, keeping later standalone comments.
    let join_comments = |following: &str| {
        if let Some((_, rest)) = note_after_comma(following) {
            return Some(format!("{}{rest}", previous_note.unwrap_or("\n")));
        }
        previous_note.map(|note| {
            format!(
                "{note}{}",
                following.strip_prefix('\n').unwrap_or(following)
            )
        })
    };
    if let Some(next) = array.get_mut(index) {
        let next_prefix = next.decor().prefix().and_then(|s| s.as_str()).unwrap_or("");
        if let Some(prefix) = join_comments(next_prefix) {
            next.decor_mut().set_prefix(prefix);
        }
    } else if let Some(trailing) = join_comments(array.trailing().as_str().unwrap_or("")) {
        array.set_trailing(trailing);
        array.set_trailing_comma(true);
    }
}

fn append_inline_rule(array: &mut Array, table: Table) {
    let mut value = Value::InlineTable(table.into_inline_table());
    if array.trailing_comma()
        && let Some((note, rest)) = array.trailing().as_str().and_then(note_after_comma)
    {
        value.decor_mut().set_prefix(note);
        array.set_trailing(format!("\n{rest}"));
    }
    array.push_formatted(value);
}

fn patch_rule(table: &mut dyn TableLike, original: Option<&EnvProxyRule>, rule: &EnvProxyRule) {
    if original.is_none() {
        table.insert("command", toml_edit::value(rule.command.as_str()));
    }
    if original.is_none_or(|old| old.with != rule.with) {
        set_value(
            table,
            "with",
            Value::Array(rule.with.iter().map(String::as_str).collect::<Array>()),
        );
    }
    if original.is_none_or(|old| old.enabled) != rule.enabled {
        set_value(table, "enabled", rule.enabled.into());
    }
}

fn set_value(table: &mut dyn TableLike, key: &str, mut new: Value) {
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        *new.decor_mut() = old.decor().clone();
        *old = new;
    } else {
        table.insert(key, Item::Value(new));
    }
}
