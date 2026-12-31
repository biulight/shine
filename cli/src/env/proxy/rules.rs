//! Resolve user rules and project restrictions separately. Edit only a unique rule.
use super::{
    Config, ProxyManifest, capture_file, capture_sync, manifest_path, transaction::LockedScope,
};
use crate::config::{
    CURRENT_RUNTIME_SCHEMA_VERSION, ConfigInput, EnvProxyRule, ProxyMapping, config_parse_error,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::Path;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effective {
    Absent,
    Disabled,
    Enabled,
}

/// Keep project restrictions out of the user mapping and its binding proof.
pub(super) struct View<'a> {
    config: &'a Config,
    disabled: Vec<&'a str>,
    windows: bool,
}

pub(super) fn project_disables(proxy: Option<&toml::Value>, windows: bool) -> Result<Vec<&str>> {
    const INVALID: &str = "invalid project proxy settings. Only proxy.disable with a list of bare command names is supported";
    let mut disabled = Vec::new();
    if let Some(proxy) = proxy {
        let table = proxy.as_table().context(INVALID)?;
        ensure!(table.keys().all(|key| key == "disable"), "{INVALID}");
        if let Some(names) = table.get("disable") {
            for value in names.as_array().context(INVALID)? {
                let name = value.as_str().context(INVALID)?;
                ensure!(
                    super::validate_install_command(name, windows).is_ok(),
                    "{INVALID}"
                );
                disabled.push(name);
            }
        }
    }
    Ok(disabled)
}

impl<'a> View<'a> {
    pub(super) fn read(config: &'a Config, windows: bool) -> Result<Self> {
        Ok(Self {
            config,
            disabled: project_disables(config.project_proxy.as_ref(), windows)?,
            windows,
        })
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (&str, &[String])> {
        let user = self
            .config
            .env_proxy
            .iter()
            .map(|r| (r.command.as_str(), r.mappings()));
        let project = self
            .config
            .project_env_proxy
            .iter()
            .map(|r| r.command.as_str())
            .chain(self.disabled.iter().copied());
        user.chain(project.map(|name| (name, &[][..])))
    }

    fn user(&self, command: &str) -> Result<Option<&EnvProxyRule>> {
        let user =
            EnvProxyRule::unique_for_platform(&self.config.env_proxy, command, self.windows)?;
        ensure!(
            user.is_none_or(|rule| rule.command == command),
            "proxy command case differs from the user rule; use the recorded spelling"
        );
        Ok(user)
    }

    fn project(&self, command: &str) -> Result<(Option<&EnvProxyRule>, bool)> {
        let legacy = EnvProxyRule::unique_for_platform(
            &self.config.project_env_proxy,
            command,
            self.windows,
        )?;
        let mut matches = self.disabled.iter().filter(|name| {
            **name == command || (self.windows && name.eq_ignore_ascii_case(command))
        });
        let disabled = matches.next().is_some();
        ensure!(
            !disabled || (legacy.is_none() && matches.next().is_none()),
            "ambiguous project proxy restrictions; review duplicate entries for this command"
        );
        Ok((legacy, disabled))
    }

    // Source selection can clear the historical overlay risk only after it
    // proves complete project coverage. Legacy execution cannot.
    pub(super) fn before_source_selection(&self, command: &str) -> Result<Effective> {
        let user = self.user(command)?;
        let (legacy, disabled) = self.project(command)?;
        if let Some(rule) = legacy {
            ensure!(
                !rule.is_bound(),
                "project proxy rules cannot carry a user authorization"
            );
            ensure!(
                !rule.enabled,
                "legacy project proxy mapping cannot authorize injection; review the target and user mapping before migration"
            );
        }
        if disabled || legacy.is_some() || user.is_some_and(|r| !r.enabled) {
            return Ok(Effective::Disabled);
        }
        if user.is_none() {
            return Ok(Effective::Absent);
        }
        Ok(Effective::Enabled)
    }

    pub(super) fn effective(&self, command: &str) -> Result<Effective> {
        let state = self.before_source_selection(command)?;
        ensure!(
            state != Effective::Enabled || !self.config.legacy_project.overlay,
            "legacy project overlay may change the credential source; review the project values and target before migration"
        );
        Ok(state)
    }

    pub(super) fn status<'s>(
        &self,
        manifest: &'s ProxyManifest,
        command: &'s str,
    ) -> Result<(Effective, &'s str)> {
        let effective = if matches!(
            manifest.entries.get(command),
            Some(super::Receipt::Bound { .. })
        ) {
            self.before_source_selection(command)?
        } else {
            self.effective(command)?
        };
        // A project restriction identifies the command, but only the receipt
        // supplies the launcher spelling for a project-only installation.
        let installed =
            if self.windows && effective == Effective::Disabled && self.user(command)?.is_none() {
                let mut names = manifest
                    .entries
                    .keys()
                    .filter(|name| name.eq_ignore_ascii_case(command));
                match (names.next(), names.next()) {
                    (Some(name), None) => name.as_str(),
                    _ => command,
                }
            } else {
                command
            };
        manifest.association(self.config, installed, self.windows)?;
        Ok((effective, installed))
    }

    pub(super) async fn installation_status(
        &self,
        manifest: &ProxyManifest,
        command: &str,
    ) -> Result<Effective> {
        let (effective, installed) = self.status(manifest, command)?;
        let state = self.config.shine_dir();
        match manifest.entries.get(installed) {
            Some(super::Receipt::Bound { .. }) => {
                super::checked_launchers(state, installed, self.windows, None)
                    .await.context("bound proxy launchers are incomplete or changed. Review and explicitly rebind or uninstall")?;
            }
            Some(super::Receipt::Legacy(target)) if effective != Effective::Enabled => {
                super::checked_launchers(state, installed, self.windows, Some(target))
                    .await.context("legacy launcher is missing, changed or unbound. Explicitly rebind or uninstall the proxy")?;
            }
            _ => {}
        }
        Ok(effective)
    }

    // Inspection reports policy without opening sidecars or resolving credentials.
    pub(super) async fn describe(
        &self,
        manifest: &ProxyManifest,
        command: &str,
    ) -> Result<&'static str> {
        match self.installation_status(manifest, command).await? {
            Effective::Absent => match manifest.entries.get(command) {
                Some(super::Receipt::Legacy(target)) => {
                    ensure!(
                        target.is_file(),
                        "legacy proxy target is missing or unavailable. Restore the program, rebind or uninstall the proxy"
                    );
                    Ok("pass-through, no user rule")
                }
                _ => Ok("not configured"),
            },
            Effective::Disabled => {
                let (legacy, disabled) = self.project(command)?;
                Ok(if disabled || legacy.is_some() {
                    if self.user(command)?.is_some_and(|r| !r.enabled) {
                        "disabled by project and user"
                    } else {
                        "disabled by project"
                    }
                } else {
                    "disabled by user"
                })
            }
            Effective::Enabled => match self.user(command)?.map(|rule| &rule.mapping) {
                Some(ProxyMapping::Bound {
                    source: crate::config::ProxySource::Project,
                    ..
                }) => Ok("enabled, source project"),
                Some(ProxyMapping::Bound { .. }) if self.config.legacy_project.overlay => {
                    Ok("enabled, legacy overlay requires complete project values")
                }
                Some(ProxyMapping::Bound { .. }) => Ok("enabled, source inherit"),
                _ => Ok("enabled, rebind required"),
            },
        }
    }

    pub(super) fn project_toggle(&self, command: &str, enabled: bool) -> Result<Option<RuleEdit>> {
        let user = self.user(command)?;
        let (legacy, disabled) = self.project(command)?;
        if legacy.is_none() && user.is_some_and(EnvProxyRule::is_bound) && enabled == disabled {
            return Ok(Some(RuleEdit::ProjectList { enabled }));
        }
        if disabled {
            ensure!(
                !enabled,
                "cannot clear proxy.disable with enable --project. Review the project restriction before migration"
            );
            return Ok(None);
        }
        Ok(Some(RuleEdit::ProjectToggle {
            enabled,
            has_user: user.is_some(),
        }))
    }
}

pub(super) enum RuleEdit {
    Install(EnvProxyRule),
    Toggle { enabled: bool },
    ProjectList { enabled: bool },
    ProjectToggle { enabled: bool, has_user: bool },
    Remove,
}

pub(super) async fn save_locked(
    scope: &LockedScope,
    config: &Config,
    path: &Path,
    command: &str,
    edit: RuleEdit,
) -> Result<()> {
    scope.guard.verify_for(config, path)?;
    let receipt = manifest_path(config.shine_dir());
    // A partially published grant can still have a legacy user rule.
    let manifest = if matches!(edit, RuleEdit::Toggle { .. } | RuleEdit::ProjectList { .. }) {
        let snapshot = capture_file(&receipt).await?;
        let parsed = ProxyManifest::parse(snapshot.as_ref())?;
        if matches!(
            parsed
                .association(config, command, cfg!(windows))
                .context("cannot toggle an inconsistent bound proxy; explicitly rebind it")?,
            super::Association::Bound(_)
        ) {
            super::checked_launchers(config.shine_dir(), command, cfg!(windows), None)
                .await
                .context("cannot toggle an incomplete bound proxy; explicitly rebind it")?;
        }
        Some(snapshot)
    } else {
        None
    };
    let input = config
        .config_inputs
        .iter()
        .find(|input| input.path == path)
        .context("missing proxy rule snapshot")?;
    scope.verify()?;
    config.verify_loaded_inputs("proxy toggle")?;
    let text = input.contents.as_deref().unwrap_or_default();
    let contents = render(text, command, edit, false, cfg!(windows))?;
    if contents == text {
        return Ok(());
    }
    scope.guard.verify_edit()?;
    let input = input.clone();
    let config = config.clone();
    let scope = scope.clone();
    let destination = super::OutputPath::new(config.shine_dir(), path)?;
    let published = destination.resolved.clone();
    crate::persist::write_private_checked(
        &destination.resolved,
        contents.into_bytes(),
        input.contents.is_some(),
        Some(0o600),
        move |original| {
            // Windows may verify the old file at its backup name after
            // replacement. Only the pre-publication path still holds the old config.
            if original == published {
                config.verify_loaded_inputs("proxy toggle")?;
            }
            anyhow::ensure!(
                ConfigInput::capture_sync(original)?.contents == input.contents,
                "proxy rule changed; retry the command"
            );
            if let Some(expected) = &manifest {
                anyhow::ensure!(
                    capture_sync(&receipt)? == *expected,
                    "proxy manifest changed; retry the command"
                );
            }
            scope.guard.verify_edit()?;
            scope.verify()
        },
    )
    .await
}

pub(super) fn render(
    text: &str,
    command: &str,
    edit: RuleEdit,
    new_global: bool,
    windows: bool,
) -> Result<String> {
    #[derive(Deserialize)]
    struct Rules {
        #[serde(default)]
        env_proxy: Vec<EnvProxyRule>,
    }
    let Rules { env_proxy } = toml::from_str(text)
        .map_err(config_parse_error)
        .context("parsing env proxy rules")?;
    let original = EnvProxyRule::unique_for_platform(&env_proxy, command, windows)?;
    ensure!(
        original.is_none_or(|rule| !rule.is_bound())
            || matches!(&edit, RuleEdit::Remove | RuleEdit::Toggle { .. })
            || matches!(&edit, RuleEdit::Install(rule) if rule.is_bound()),
        "cannot edit a bound proxy rule with the legacy writer"
    );
    // A project-only launcher can have a different case from its existing
    // restriction. Repeating that disable has no edit to authorize.
    if matches!(
        edit,
        RuleEdit::ProjectToggle {
            enabled: false,
            has_user: false
        }
    ) && original.is_some_and(|rule| !rule.enabled)
    {
        return Ok(text.to_owned());
    }
    ensure!(
        original.is_none_or(|rule| rule.command == command),
        "proxy command case differs from a stored rule; review the recorded spelling"
    );
    let desired = match edit {
        RuleEdit::Install(mut rule) => {
            if let Some(old) = original {
                rule.enabled = old.enabled;
            }
            Some(rule)
        }
        RuleEdit::ProjectList { enabled } => {
            ensure!(
                original.is_none(),
                "cannot replace a legacy project restriction"
            );
            return edit_project_list(text, command, enabled, windows);
        }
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
            Some(EnvProxyRule::legacy(
                command,
                original
                    .map(|rule| rule.mappings().to_vec())
                    .unwrap_or_default(),
                false,
            ))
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
    if !new_global && original == desired.as_ref() {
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
    let selected = env_proxy.iter().position(|rule| rule.command == command);
    if let Some(index) = selected {
        if let Some(rule) = desired {
            let table = entries[index]
                .as_table_like_mut()
                .context("expected proxy rule table")?;
            patch_rule(table, original, &rule);
        } else {
            remove_rule(&mut doc, index)?;
        }
    } else if let Some(rule) = desired {
        let mut table = Table::new();
        patch_rule(&mut table, None, &rule);
        if let Some(tables) = entries.as_array_of_tables_mut() {
            tables.push(table);
        } else {
            append_inline_value(
                entries
                    .as_array_mut()
                    .context("expected inline proxy rules")?,
                Value::InlineTable(table.into_inline_table()),
            );
        }
    }
    Ok(doc.to_string())
}

// View has already checked both representations on the locked project input.
// Keep the surrounding table (including inline or dotted syntax) and its notes.
fn edit_project_list(text: &str, command: &str, enabled: bool, windows: bool) -> Result<String> {
    let mut doc = text.parse::<DocumentMut>().map_err(config_parse_error)?;
    edit_disables(&mut doc, command, enabled, windows)?;
    Ok(doc.to_string())
}

fn edit_disables(doc: &mut DocumentMut, command: &str, enabled: bool, windows: bool) -> Result<()> {
    let names = doc
        .entry("proxy")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("expected project proxy table")?
        .entry("disable")
        .or_insert(toml_edit::value(Array::new()))
        .as_array_mut()
        .context("expected proxy.disable array")?;
    let index = names.iter().position(|v| {
        v.as_str()
            .is_some_and(|s| s == command || (windows && s.eq_ignore_ascii_case(command)))
    });
    if enabled {
        remove_inline_rule(names, index.context("missing project restriction")?);
    } else {
        ensure!(index.is_none(), "duplicate project restriction");
        append_inline_value(names, command.into());
    }
    Ok(())
}

fn remove_rule(doc: &mut DocumentMut, index: usize) -> Result<()> {
    let entries = doc.get_mut("env_proxy").context("missing proxy rules")?;
    let empty = if let Some(tables) = entries.as_array_of_tables_mut() {
        tables.remove(index);
        tables.is_empty()
    } else {
        let array = entries
            .as_array_mut()
            .context("expected inline proxy rules")?;
        remove_inline_rule(array, index);
        array.is_empty()
    };
    if empty {
        doc.remove("env_proxy");
    }
    Ok(())
}

/// The caller has checked the rule and its index against the captured project.
pub(super) fn move_disable(doc: &mut DocumentMut, index: usize, command: &str) -> Result<()> {
    remove_rule(doc, index)?;
    edit_disables(doc, command, false, cfg!(windows))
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

fn append_inline_value(array: &mut Array, mut value: Value) {
    if array.trailing_comma()
        && let Some((note, rest)) = array.trailing().as_str().and_then(note_after_comma)
    {
        value.decor_mut().set_prefix(note);
        array.set_trailing(format!("\n{rest}"));
    }
    array.push_formatted(value);
}

// Follow the same source/destination pair across spelling and order changes.
// A comment after a comma belongs to the preceding mapping, not the next one.
fn edited_mappings(old: &Array, mappings: &[String]) -> Array {
    fn pair(s: &str) -> (&str, &str) {
        s.split_once('=').unwrap_or((s, s))
    }
    fn raw(text: Option<&toml_edit::RawString>) -> &str {
        text.and_then(|s| s.as_str()).unwrap_or("")
    }
    fn join(note: &str, rest: &str) -> String {
        if !note.is_empty() && !rest.starts_with('\n') {
            format!("{note}\n{rest}")
        } else {
            format!("{note}{rest}")
        }
    }

    let mut retained = std::collections::BTreeMap::new();
    let trailing = old.trailing().as_str().unwrap_or("");
    let mut leading = old.get(0).map_or(trailing, |v| raw(v.decor().prefix()));
    let mut indent = None;
    for (index, value) in old.iter().enumerate() {
        let mut item = value.clone();
        let after = match old.get(index + 1) {
            Some(next) => raw(next.decor().prefix()),
            None if old.trailing_comma() => trailing,
            // Without a final comma the last value owns the closing whitespace.
            None => {
                item.decor_mut().set_suffix("");
                raw(value.decor().suffix())
            }
        };
        // Leave the newline with the next item in case its predecessor changes.
        let note = note_after_comma(after).map_or("", |(line, _)| line.trim_end_matches('\n'));
        if let Some(pos) = leading.rfind('\n') {
            indent = Some(&leading[pos..]);
        }
        item.decor_mut().set_prefix(leading);
        if let Some(text) = value.as_str() {
            retained.insert(pair(text), (item, note));
        }
        leading = &after[note.len()..];
    }

    let mut out = Array::new();
    let mut previous = "";
    for mapping in mappings {
        let (mut item, note) = retained.remove(&pair(mapping)).unwrap_or_else(|| {
            let mut new = Value::from(mapping.as_str());
            new.decor_mut()
                .set_prefix(indent.unwrap_or(if out.is_empty() { "" } else { " " }));
            (new, "")
        });
        if item.as_str() != Some(mapping) {
            // A=A and A have the same identity. Save the requested spelling.
            let decor = item.decor().clone();
            item = Value::from(mapping.as_str());
            *item.decor_mut() = decor;
        }
        let before = join(previous, raw(item.decor().prefix()));
        item.decor_mut().set_prefix(before);
        out.push_formatted(item);
        previous = note;
    }
    out.set_trailing_comma(old.trailing_comma());
    out.set_trailing(join(previous, leading));
    out
}

fn patch_rule(table: &mut dyn TableLike, original: Option<&EnvProxyRule>, rule: &EnvProxyRule) {
    if original.is_none() {
        table.insert("command", toml_edit::value(rule.command.as_str()));
    }
    if original.is_none_or(|old| old.mapping != rule.mapping) {
        let key = match &rule.mapping {
            ProxyMapping::Legacy { .. } => "with",
            ProxyMapping::Bound {
                grant_id, source, ..
            } => {
                // Standalone comments belong to the key, trailing ones to the value.
                if let Some(key) = table.key("with") {
                    let decor = key.leaf_decor().clone();
                    let previous = table.remove("with").expect("existing mapping");
                    table.insert("mappings", previous);
                    *table
                        .key_mut("mappings")
                        .expect("inserted mapping")
                        .leaf_decor_mut() = decor;
                }
                set_value(table, "grant_id", grant_id.as_str().into());
                set_value(table, "source", source.name().into());
                "mappings"
            }
        };
        if original.is_none_or(|r| r.mappings() != rule.mappings()) {
            let mappings = rule.mappings();
            let array = match table.get(key).and_then(Item::as_array) {
                Some(old) => edited_mappings(old, mappings),
                None => mappings.iter().map(String::as_str).collect(),
            };
            set_value(table, key, Value::Array(array));
        }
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
