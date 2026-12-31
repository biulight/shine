//! Pure Preset metadata migration assessment.
//!
//! Candidate bytes remain process-local. The serializable report carries only
//! logical identities, hashes, actions, and stable diagnostics.

use super::{PresetSnapshot, PresetSourceKind};
pub use crate::digest::sha256_hex as sha256;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use toml_edit::{DocumentMut, Item, Value, value};

mod env;

pub const PRESET_MIGRATION_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PresetMigrationSeverityV1 {
    Advisory,
    Blocker,
}

#[derive(Clone, Copy, Debug, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PresetMigrationActionV1 {
    Update,
    RemoveOverride,
}

#[derive(Clone, Copy, Debug, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PresetMigrationStatusV1 {
    Current,
    Pending,
    Blocked,
    Applied,
    PartiallyApplied,
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetMigrationDiagnosticV1 {
    pub severity: PresetMigrationSeverityV1,
    pub code: String,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_layer: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetMigrationFileV1 {
    pub target: String,
    pub source_layer: String,
    pub action: PresetMigrationActionV1,
    pub operations: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_schema_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_schema_version: Option<u32>,
    pub original_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_sha256: Option<String>,
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetMigrationSummaryV1 {
    pub files: usize,
    pub changes: usize,
    pub blockers: usize,
    pub advisories: usize,
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetMigrationReportV1 {
    pub schema_version: u32,
    pub scope: String,
    pub status: PresetMigrationStatusV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_set: Option<String>,
    pub summary: PresetMigrationSummaryV1,
    pub files: Vec<PresetMigrationFileV1>,
    pub diagnostics: Vec<PresetMigrationDiagnosticV1>,
}

#[derive(Clone, Debug)]
pub struct PresetMigrationEdit {
    pub logical_path: String,
    pub physical_path: PathBuf,
    pub source_layer: String,
    pub operations: Vec<String>,
    pub original: Vec<u8>,
    pub candidate: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct PresetMigrationPlan {
    pub report: PresetMigrationReportV1,
    pub edits: Vec<PresetMigrationEdit>,
}

#[derive(Clone, Debug)]
pub struct PresetMigrationBaseline<'a> {
    pub current: &'a PresetSnapshot,
    pub legacy_metadata_sha256: &'a BTreeMap<String, BTreeSet<String>>,
}

pub fn plan_preset_migration(
    snapshot: &PresetSnapshot,
    scope: impl Into<String>,
    selected_targets: Option<&BTreeSet<String>>,
    baseline: Option<PresetMigrationBaseline<'_>>,
) -> PresetMigrationPlan {
    let mut edits = Vec::new();
    let mut diagnostics = Vec::new();
    let mut categories = BTreeSet::new();

    for logical in snapshot.paths() {
        let Some(target) = category_target(logical) else {
            continue;
        };
        if selected_targets.is_some_and(|selected| !selected.contains(&target)) {
            continue;
        }
        categories.insert(target);
    }

    for target in &categories {
        let metadata_path = format!("{target}/shine.toml");
        let Some(original) = snapshot.get(&metadata_path) else {
            if target.starts_with("app/") || target.starts_with("shell/") {
                diagnostics.push(diagnostic(
                    PresetMigrationSeverityV1::Advisory,
                    "legacy_metadata",
                    target,
                    "legacy metadata remains compatible; add shine.toml when adopting the current authoring schema",
                ));
            }
            continue;
        };

        if let Some(candidate) =
            known_builtin_candidate(snapshot, &metadata_path, original, baseline.as_ref())
        {
            let requires_trust_review = baseline
                .as_ref()
                .and_then(|baseline| baseline.current.get(&metadata_path))
                .is_some_and(|current| !executable_paths(&metadata_path, current).is_empty())
                && source_layer(snapshot, &metadata_path) != "embedded"
                && target.starts_with("app/");
            let operations = if candidate.is_some() {
                vec!["rebase_released_builtin_metadata".to_string()]
            } else {
                vec!["remove_legacy_metadata_override".to_string()]
            };
            push_edit(
                snapshot,
                &metadata_path,
                original,
                candidate,
                operations,
                &mut edits,
                &mut diagnostics,
            );
            if requires_trust_review {
                diagnostics.push(diagnostic(
                    PresetMigrationSeverityV1::Advisory,
                    "external_code_trust_review_required",
                    target,
                    "migration never creates trust grants; migrated external executable code still requires a separate trust review",
                ));
            }
            continue;
        }

        match target.split_once('/').map(|(kind, _)| kind) {
            Some("app") => plan_app(
                snapshot,
                target,
                &metadata_path,
                original,
                &mut edits,
                &mut diagnostics,
            ),
            Some("shell") => plan_shell(
                snapshot,
                target,
                &metadata_path,
                original,
                &mut edits,
                &mut diagnostics,
            ),
            Some("sys") => plan_sys(target, original, &mut diagnostics),
            _ => {}
        }
    }

    for item in &mut diagnostics {
        item.source_layer = diagnostic_source_layer(snapshot, &item.target);
    }
    diagnostics.sort_by(|left, right| {
        (&left.target, &left.code, &left.message).cmp(&(&right.target, &right.code, &right.message))
    });
    edits.sort_by(|left, right| left.logical_path.cmp(&right.logical_path));
    let blockers = diagnostics
        .iter()
        .filter(|item| item.severity == PresetMigrationSeverityV1::Blocker)
        .count();
    let advisories = diagnostics.len() - blockers;
    let files = edits
        .iter()
        .map(|edit| PresetMigrationFileV1 {
            target: edit.logical_path.clone(),
            source_layer: source_layer(snapshot, &edit.logical_path).to_string(),
            action: if edit.candidate.is_some() {
                PresetMigrationActionV1::Update
            } else {
                PresetMigrationActionV1::RemoveOverride
            },
            operations: edit.operations.clone(),
            original_schema_version: metadata_schema_version(&edit.logical_path, &edit.original),
            candidate_schema_version: edit
                .candidate
                .as_deref()
                .or_else(|| snapshot.base_bytes(&edit.logical_path))
                .and_then(|bytes| metadata_schema_version(&edit.logical_path, bytes)),
            original_sha256: sha256(&edit.original),
            candidate_sha256: edit
                .candidate
                .as_deref()
                .or_else(|| snapshot.base_bytes(&edit.logical_path))
                .map(sha256),
        })
        .collect::<Vec<_>>();
    let status = if blockers > 0 {
        PresetMigrationStatusV1::Blocked
    } else if edits.is_empty() {
        PresetMigrationStatusV1::Current
    } else {
        PresetMigrationStatusV1::Pending
    };
    PresetMigrationPlan {
        report: PresetMigrationReportV1 {
            schema_version: PRESET_MIGRATION_SCHEMA_VERSION,
            scope: scope.into(),
            status,
            backup_set: None,
            summary: PresetMigrationSummaryV1 {
                files: categories.len(),
                changes: edits.len(),
                blockers,
                advisories,
            },
            files,
            diagnostics,
        },
        edits,
    }
}

fn known_builtin_candidate(
    snapshot: &PresetSnapshot,
    logical: &str,
    original: &[u8],
    baseline: Option<&PresetMigrationBaseline<'_>>,
) -> Option<Option<Vec<u8>>> {
    if logical.starts_with("sys/") {
        return None;
    }
    let baseline = baseline?;
    if !baseline
        .legacy_metadata_sha256
        .get(logical)
        .is_some_and(|hashes| hashes.contains(&sha256(original)))
    {
        return None;
    }
    let current = baseline.current.get(logical)?;
    for executable in executable_paths(logical, current) {
        let expected = baseline.current.get(&executable)?;
        if snapshot.get(&executable) != Some(expected) {
            return None;
        }
    }
    if snapshot.is_overlay(logical) && snapshot.base_bytes(logical) == Some(current) {
        Some(None)
    } else {
        Some(Some(current.to_vec()))
    }
}

fn executable_paths(logical: &str, current: &[u8]) -> BTreeSet<String> {
    let Ok(value) = toml::from_slice::<toml::Value>(current) else {
        return BTreeSet::new();
    };
    let prefix = logical.trim_end_matches("shine.toml");
    let mut paths = BTreeSet::new();
    let kind = logical.split('/').next().unwrap_or_default();
    if kind == "app" {
        collect_app_scripts(&value, prefix, &mut paths);
    } else if kind == "shell" {
        for file in value
            .get("files")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(source) = file.get("source").and_then(toml::Value::as_str) {
                paths.insert(format!("{prefix}{source}"));
            }
        }
    }
    collect_declared_executables(&value, prefix, &mut paths);
    paths
}

fn collect_app_scripts(value: &toml::Value, prefix: &str, paths: &mut BTreeSet<String>) {
    let mut add = |entry: &toml::Value, field: &str| {
        if let Some(script) = entry.get(field).and_then(toml::Value::as_str) {
            let path = std::path::Path::new(prefix).join(script);
            paths.insert(super::path_text::preset_path(&path));
        }
    };
    if let Some(artifact) = value.get("artifact") {
        add(artifact, "script");
        add(artifact, "teardown");
    }
    for key in ["post_install", "post_upgrade"] {
        if let Some(hooks) = value.get(key) {
            match hooks {
                toml::Value::Array(entries) => {
                    for entry in entries {
                        add(entry, "script");
                    }
                }
                entry => add(entry, "script"),
            }
        }
    }
    if let Some(files) = value.get("files").and_then(toml::Value::as_array) {
        for generator in files.iter().filter_map(|file| file.get("generator")) {
            add(generator, "script");
            if let Some(fallback) = generator.get("fallback") {
                add(fallback, "script");
            }
        }
    }
}

fn collect_declared_executables(value: &toml::Value, prefix: &str, paths: &mut BTreeSet<String>) {
    match value {
        toml::Value::Table(table) => {
            if let Some(filesystem) = table
                .get("permissions")
                .and_then(|permissions| permissions.get("filesystem"))
                .and_then(toml::Value::as_array)
            {
                for entry in filesystem {
                    let preset = entry.get("base").and_then(toml::Value::as_str) == Some("preset");
                    let execute = entry
                        .get("access")
                        .and_then(toml::Value::as_array)
                        .is_some_and(|items| {
                            items.iter().any(|item| item.as_str() == Some("execute"))
                        });
                    if preset
                        && execute
                        && let Some(path) = entry.get("path").and_then(toml::Value::as_str)
                    {
                        paths.insert(format!("{prefix}{path}"));
                    }
                }
            }
            for child in table.values() {
                collect_declared_executables(child, prefix, paths);
            }
        }
        toml::Value::Array(values) => {
            for child in values {
                collect_declared_executables(child, prefix, paths);
            }
        }
        _ => {}
    }
}

fn plan_app(
    snapshot: &PresetSnapshot,
    target: &str,
    logical: &str,
    original: &[u8],
    edits: &mut Vec<PresetMigrationEdit>,
    diagnostics: &mut Vec<PresetMigrationDiagnosticV1>,
) {
    let Ok(mut document) = std::str::from_utf8(original)
        .ok()
        .and_then(|text| text.parse::<DocumentMut>().ok())
        .ok_or(())
    else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "invalid_app_metadata",
            target,
            "shine.toml is not valid UTF-8 TOML",
        ));
        return;
    };
    let Ok(parsed) = toml::from_slice::<toml::Value>(original) else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "invalid_app_metadata",
            target,
            "shine.toml could not be parsed",
        ));
        return;
    };
    let Some(version) = app_schema_version(&parsed) else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "invalid_app_metadata",
            target,
            "metadata_schema_version must be an unsigned integer",
        ));
        return;
    };
    if !(1..=super::app_metadata::CURRENT_METADATA_SCHEMA_VERSION).contains(&version) {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "unsupported_app_metadata_schema",
            target,
            "App metadata schema version is outside the supported range",
        ));
        return;
    }
    let category = target.strip_prefix("app/").unwrap_or_default();
    let mut operations = Vec::new();
    if version < 2 {
        document
            .as_table_mut()
            .insert("metadata_schema_version", value(2));
        operations.push("set_app_metadata_schema_v2".to_string());
    }
    for key in ["post_install", "post_upgrade"] {
        let removed = match remove_recursive_hooks(&mut document, key, category) {
            Ok(removed) => removed,
            Err(message) => {
                diagnostics.push(diagnostic(
                    PresetMigrationSeverityV1::Blocker,
                    "invalid_app_metadata",
                    target,
                    &format!("{key}: {message}"),
                ));
                return;
            }
        };
        if removed {
            operations.push("remove_recursive_artifact_hook".to_string());
        }
    }
    match env::migrate("app", &mut document) {
        Ok(true) => {
            operations.push("structure_env_declarations".to_string());
        }
        Ok(false) => {}
        Err(_) => {
            diagnostics.push(diagnostic(PresetMigrationSeverityV1::Blocker, "env_manual_migration_required", target,
                "env migration needs valid mappings and explicit, consistent sensitivity; correct permissions before migration"));
            return;
        }
    }
    if !operations.is_empty() {
        let removed_hook = operations
            .iter()
            .any(|op| op == "remove_recursive_artifact_hook");
        let before = edits.len();
        push_edit(
            snapshot,
            logical,
            original,
            Some(document.to_string().into_bytes()),
            operations,
            edits,
            diagnostics,
        );
        if edits.len() > before && removed_hook {
            diagnostics.push(diagnostic(
                PresetMigrationSeverityV1::Advisory,
                "recursive_artifact_hook_removed",
                target,
                "the recursive artifact hook was removed; artifact application is now an explicit operation",
            ));
        }
    }
}

fn remove_recursive_hooks(
    document: &mut DocumentMut,
    key: &str,
    category: &str,
) -> Result<bool, &'static str> {
    let Some(item) = document.get_mut(key) else {
        return Ok(false);
    };
    let matches = |hook: &dyn toml_edit::TableLike| -> Result<bool, &'static str> {
        if hook.get("command").and_then(Item::as_str) != Some("shine") {
            return Ok(false);
        }
        super::app_metadata::check_command_hook_fields(
            hook.contains_key("script"),
            hook.contains_key("runtime"),
        )?;
        let Some(args) = hook.get("args") else {
            return Ok(false);
        };
        let args = args
            .as_array()
            .ok_or("App hook args must be an array of strings")?;
        if args.iter().any(|arg| arg.as_str().is_none()) {
            return Err("App hook args must be an array of strings");
        }
        Ok(args
            .iter()
            .map(Value::as_str)
            .eq(["app", "artifact", "apply", category].map(Some)))
    };
    let empty = match item {
        Item::ArrayOfTables(tables) => {
            let before = tables.len();
            for i in (0..before).rev() {
                if matches(tables.get(i).expect("existing table index"))? {
                    tables.remove(i);
                }
            }
            if tables.len() == before {
                return Ok(false);
            }
            tables.is_empty()
        }
        Item::Value(Value::Array(array)) => {
            let before = array.len();
            for i in (0..before).rev() {
                if let Some(table) = array.get(i).and_then(Value::as_inline_table)
                    && matches(table)?
                {
                    array.remove(i);
                }
            }
            if array.len() == before {
                return Ok(false);
            }
            array.is_empty()
        }
        _ => {
            let Some(table) = item.as_table_like() else {
                return Ok(false);
            };
            if !matches(table)? {
                return Ok(false);
            }
            true
        }
    };
    if empty {
        document.remove(key);
    }
    Ok(true)
}

fn plan_shell(
    snapshot: &PresetSnapshot,
    target: &str,
    logical: &str,
    original: &[u8],
    edits: &mut Vec<PresetMigrationEdit>,
    diagnostics: &mut Vec<PresetMigrationDiagnosticV1>,
) {
    let Some(mut document) = std::str::from_utf8(original)
        .ok()
        .and_then(|text| text.parse::<DocumentMut>().ok())
    else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "invalid_shell_metadata",
            target,
            "shine.toml could not be parsed",
        ));
        return;
    };
    match env::migrate("shell", &mut document) {
        Ok(true) => push_edit(snapshot, logical, original, Some(document.to_string().into_bytes()), vec!["structure_env_declarations".into()], edits, diagnostics),
        Ok(false) => {},
        Err(_) => diagnostics.push(diagnostic(PresetMigrationSeverityV1::Blocker, "env_manual_migration_required", target,
            "env migration needs valid mappings and explicit, consistent sensitivity; correct permissions before migration")),
    }
}

fn plan_sys(target: &str, original: &[u8], diagnostics: &mut Vec<PresetMigrationDiagnosticV1>) {
    let Ok(value) = toml::from_slice::<toml::Value>(original) else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "invalid_sys_metadata",
            target,
            "shine.toml could not be parsed",
        ));
        return;
    };
    let version = value
        .get("version")
        .map_or(Some(1), |v| v.as_integer()?.try_into().ok());
    let (code, message) = match version {
        Some(2) => return,
        Some(1) => (
            "sys_v1_manual_migration_required",
            "Sys v1 dispatchers must be split into v2 detect/install items; see the Sys Preset v2 migration guide".to_owned(),
        ),
        Some(version) => (
            "unsupported_sys_version",
            super::sys_manifest::unsupported_sys_version(version),
        ),
        _ => ("invalid_sys_metadata", "Sys version must be an unsigned integer".to_owned()),
    };
    diagnostics.push(diagnostic(
        PresetMigrationSeverityV1::Blocker,
        code,
        target,
        &message,
    ));
}

fn push_edit(
    snapshot: &PresetSnapshot,
    logical: &str,
    original: &[u8],
    candidate: Option<Vec<u8>>,
    operations: Vec<String>,
    edits: &mut Vec<PresetMigrationEdit>,
    diagnostics: &mut Vec<PresetMigrationDiagnosticV1>,
) {
    let candidate = match candidate {
        Some(bytes) => {
            let Some(bytes) = preserve_metadata_line_endings(original, &bytes) else {
                diagnostics.push(diagnostic(
                    PresetMigrationSeverityV1::Blocker,
                    "mixed_metadata_line_endings",
                    logical.trim_end_matches("/shine.toml"),
                    "metadata mixes LF and CRLF; choose one line-ending style before migration",
                ));
                return;
            };
            Some(bytes)
        }
        None => None,
    };
    let Some(path) = snapshot
        .origin(logical)
        .and_then(|origin| origin.physical_path.clone())
    else {
        diagnostics.push(diagnostic(
            PresetMigrationSeverityV1::Blocker,
            "embedded_metadata_read_only",
            logical.trim_end_matches("/shine.toml"),
            "embedded Preset metadata is read-only",
        ));
        return;
    };
    edits.push(PresetMigrationEdit {
        logical_path: logical.to_string(),
        physical_path: path,
        source_layer: source_layer(snapshot, logical).to_string(),
        operations,
        original: original.to_vec(),
        candidate,
    });
}

// toml_edit writes LF even for untouched CRLF lines. Restore the source's
// uniform style before hashing/validation, without touching escaped TOML values.
// Mixed input needs an explicit author choice rather than whole-file conversion.
fn preserve_metadata_line_endings(original: &[u8], candidate: &[u8]) -> Option<Vec<u8>> {
    let lf = original.iter().filter(|&&byte| byte == b'\n').count();
    let crlf = original.windows(2).filter(|pair| *pair == b"\r\n").count();
    if crlf > 0 && crlf != lf {
        return None;
    }
    let ending: &[u8] = if crlf > 0 { b"\r\n" } else { b"\n" };
    let mut bytes = Vec::with_capacity(candidate.len());
    for line in candidate.split_inclusive(|&byte| byte == b'\n') {
        if let Some(content) = line.strip_suffix(b"\n") {
            bytes.extend_from_slice(content.strip_suffix(b"\r").unwrap_or(content));
            bytes.extend_from_slice(ending);
        } else {
            bytes.extend_from_slice(line);
        }
    }
    if original.ends_with(b"\n") && !bytes.ends_with(b"\n") {
        bytes.extend_from_slice(ending);
    } else if !original.ends_with(b"\n") && bytes.ends_with(ending) {
        bytes.truncate(bytes.len() - ending.len());
    }
    Some(bytes)
}

fn app_schema_version(value: &toml::Value) -> Option<u32> {
    match value.get("metadata_schema_version") {
        None => Some(1),
        Some(version) => version.as_integer()?.try_into().ok(),
    }
}

fn metadata_schema_version(logical: &str, bytes: &[u8]) -> Option<u32> {
    let value = toml::from_slice::<toml::Value>(bytes).ok()?;
    if logical.starts_with("app/") {
        return app_schema_version(&value);
    }
    if logical.starts_with("sys/") {
        return value
            .get("version")
            .and_then(toml::Value::as_integer)
            .and_then(|version| u32::try_from(version).ok());
    }
    None
}

fn source_layer(snapshot: &PresetSnapshot, logical: &str) -> &'static str {
    match snapshot.origin(logical).map(|origin| origin.source_kind) {
        Some(PresetSourceKind::Embedded) => "embedded",
        Some(PresetSourceKind::External) => "external",
        Some(PresetSourceKind::Overlay) => "overlay",
        None => "unknown",
    }
}

fn category_target(logical: &str) -> Option<String> {
    let mut parts = logical.split('/');
    let kind = parts.next()?;
    let name = parts.next()?;
    let _file = parts.next()?;
    (matches!(kind, "app" | "shell" | "sys") && !name.starts_with('.'))
        .then(|| format!("{kind}/{name}"))
}

fn diagnostic(
    severity: PresetMigrationSeverityV1,
    code: &str,
    target: &str,
    message: &str,
) -> PresetMigrationDiagnosticV1 {
    PresetMigrationDiagnosticV1 {
        severity,
        code: code.to_string(),
        target: target.to_string(),
        source_layer: None,
        message: message.to_string(),
    }
}

fn diagnostic_source_layer(snapshot: &PresetSnapshot, target: &str) -> Option<String> {
    let mut parts = target.split('/');
    let kind = parts.next()?;
    let name = parts.next()?;
    let category = format!("{kind}/{name}");
    let direct = format!("{category}/shine.toml");
    if snapshot.get(&direct).is_some() {
        return Some(source_layer(snapshot, &direct).to_string());
    }
    if kind == "sys" {
        for (logical, bytes) in snapshot.iter_files() {
            if !logical.starts_with("sys/") || !logical.ends_with("/shine.toml") {
                continue;
            }
            let Ok(value) = toml::from_slice::<toml::Value>(bytes) else {
                continue;
            };
            let contains = value
                .get("items")
                .and_then(toml::Value::as_array)
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item.get("id").and_then(toml::Value::as_str) == Some(name))
                });
            if contains {
                return Some(source_layer(snapshot, logical).to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_APP_ENV: &str = "# keep\tcomment\ndescription = \"\"\"first\nsecond\"\"\"\ndest = '~/.demo'\n[artifact]\nscript = 'run.ts'\nenv = ['TOKEN=ALIAS']\n[permissions]\nschema_version = 1\nenvironment = [{name = 'TOKEN', sensitivity = 'secret'}]\n";
    const LEGACY_SHELL_ENV: &str = "# keep\tcomment\ndescription = \"\"\"first\nsecond\"\"\"\n[[files]]\nsource = 'run.ts'\nruntime = 'bun'\nenv = ['TOKEN=ALIAS']\n[files.permissions]\nschema_version = 1\nenvironment = [{name = 'TOKEN', sensitivity = 'secret'}]\n";

    fn env_snapshot(kind: &str, metadata: &[u8]) -> PresetSnapshot {
        PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(std::env::temp_dir())
            .file(format!("{kind}/demo/shine.toml"), metadata.to_vec())
            .file(format!("{kind}/demo/run.ts"), Vec::new())
            .build()
    }

    #[test]
    fn metadata_migration_preserves_line_endings_final_newline_and_values() {
        for (kind, metadata) in [("app", LEGACY_APP_ENV), ("shell", LEGACY_SHELL_ENV)] {
            for ending in ["\n", "\r\n"] {
                for final_newline in [false, true] {
                    let original = metadata.replace('\n', ending);
                    let original = if final_newline {
                        original
                    } else {
                        original.strip_suffix(ending).unwrap().to_string()
                    };
                    let snapshot = env_snapshot(kind, original.as_bytes());
                    let plan = plan_preset_migration(&snapshot, "test", None, None);
                    assert_eq!(plan.report.summary.blockers, 0);
                    assert_eq!(plan.edits.len(), 1);
                    let candidate = plan.edits[0].candidate.as_deref().unwrap();
                    assert_eq!(candidate.ends_with(b"\n"), final_newline);
                    for (index, &byte) in candidate.iter().enumerate() {
                        if byte == b'\n' {
                            assert_eq!(
                                index > 0 && candidate[index - 1] == b'\r',
                                ending == "\r\n"
                            );
                        }
                    }
                    assert!(candidate.starts_with(format!("# keep\tcomment{ending}").as_bytes()));
                    let value: toml::Value = toml::from_slice(candidate).unwrap();
                    let source_value: toml::Value = toml::from_str(&original).unwrap();
                    assert_eq!(value["description"], source_value["description"]);
                    let env = if kind == "app" {
                        &value["artifact"]["env"]
                    } else {
                        &value["files"][0]["env"]
                    };
                    assert_eq!(env[0]["source"].as_str(), Some("TOKEN"));
                    assert_eq!(env[0]["target"].as_str(), Some("ALIAS"));
                    assert_eq!(env[0]["sensitivity"].as_str(), Some("secret"));
                    assert_eq!(
                        plan.report.files[0].candidate_sha256,
                        Some(sha256(candidate))
                    );
                    assert_eq!(plan.edits[0].original, original.as_bytes());
                    let migrated = env_snapshot(kind, candidate);
                    let repeated = plan_preset_migration(&migrated, "test", None, None);
                    assert_eq!(repeated.report.status, PresetMigrationStatusV1::Current);
                    assert!(repeated.edits.is_empty());
                }
            }
        }
    }

    #[test]
    fn mixed_line_endings_block_rewrites_but_not_current_metadata() {
        for (kind, metadata) in [("app", LEGACY_APP_ENV), ("shell", LEGACY_SHELL_ENV)] {
            let original = metadata.replacen('\n', "\r\n", 1);
            let logical = format!("{kind}/demo/shine.toml");
            let snapshot = env_snapshot(kind, original.as_bytes());
            let plan = plan_preset_migration(&snapshot, "test", None, None);
            assert_eq!(plan.report.status, PresetMigrationStatusV1::Blocked);
            assert_eq!(plan.report.summary.changes, 0);
            assert_eq!(plan.report.summary.blockers, 1);
            assert_eq!(
                plan.report.diagnostics[0].code,
                "mixed_metadata_line_endings"
            );
            assert!(plan.edits.is_empty());
            assert_eq!(snapshot.get(&logical), Some(original.as_bytes()));
        }
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(std::env::temp_dir())
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version=2\r\ndest='~/.demo'\n".to_vec(),
            )
            .build();
        let plan = plan_preset_migration(&snapshot, "test", None, None);
        assert_eq!(plan.report.status, PresetMigrationStatusV1::Current);
        assert!(plan.report.diagnostics.is_empty());
    }

    #[test]
    fn app_v1_static_metadata_is_migrated_without_touching_payload() {
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                b"# keep\ndest = '~/.demo'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"secret payload\n".to_vec())
            .build();
        let plan = plan_preset_migration(&snapshot, "test", None, None);
        assert_eq!(plan.edits.len(), 1);
        let candidate = String::from_utf8(plan.edits[0].candidate.clone().unwrap()).unwrap();
        assert!(candidate.contains("# keep"));
        assert!(candidate.contains("metadata_schema_version = 2"));
        assert!(!candidate.contains("[permissions]"));
        assert_eq!(
            snapshot.get("app/demo/config.toml"),
            Some(b"secret payload\n".as_slice())
        );
    }

    #[test]
    fn safe_app_edit_is_retained_when_an_independent_sys_blocker_exists() {
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.demo'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", Vec::new())
            .file("sys/macos/shine.toml", b"version = 1\n".to_vec())
            .file("sys/macos/init.sh", b"#!/bin/sh\n".to_vec())
            .build();

        let plan = plan_preset_migration(&snapshot, "test", None, None);

        assert_eq!(plan.edits.len(), 1);
        assert_eq!(plan.report.summary.blockers, 1);
        assert_eq!(plan.report.status, PresetMigrationStatusV1::Blocked);
    }

    #[test]
    fn reusable_diagnostics_are_factual_and_do_not_embed_cli_commands() {
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.demo'\n[artifact]\nscript = 'build.ts'\n".to_vec(),
            )
            .file("app/demo/build.ts", Vec::new())
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'run.sh'\ntarget = 'run'\n".to_vec(),
            )
            .file("shell/demo/run.sh", Vec::new())
            .file(
                "sys/linux/shine.toml",
                b"version = 2\n[[items]]\nid = 'tool'\ninstall = { kind = 'script', path = 'install.sh' }\n".to_vec(),
            )
            .file("sys/linux/install.sh", Vec::new())
            .build();

        let plan = plan_preset_migration(&snapshot, "test", None, None);

        assert!(
            plan.report
                .diagnostics
                .iter()
                .all(|diagnostic| !diagnostic.message.contains("shine "))
        );
        assert!(plan.report.diagnostics.is_empty());
    }

    fn plan_app_hook(metadata: &[u8], asset: &str) -> PresetMigrationPlan {
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file("app/demo/shine.toml", metadata.to_vec())
            .file(format!("app/demo/{asset}"), Vec::new())
            .build();
        let plan = plan_preset_migration(&snapshot, "test", None, None);
        assert_eq!(plan.report.summary.blockers, 0);
        plan
    }

    #[test]
    fn recursive_artifact_hook_is_removed_but_other_hooks_remain() {
        let metadata = br#"dest = '~/.demo'
post_install = [{ command = 'shine', args = ['app', 'artifact', 'apply', 'demo'] }]
post_upgrade = [{ command = 'shine', args = ['app', 'artifact', 'apply', 'other'] }]
[artifact]
script = 'build.ts'
"#;
        let plan = plan_app_hook(metadata, "build.ts");
        let candidate = std::str::from_utf8(plan.edits[0].candidate.as_deref().unwrap()).unwrap();
        assert!(!candidate.contains("'demo'"));
        assert!(candidate.contains("'other'"));
    }

    #[test]
    fn single_recursive_artifact_hook_is_removed_exactly() {
        let metadata = br#"dest = '~/.demo'
post_install = { command = 'shine', args = ['app', 'artifact', 'apply', 'demo'] }
[[files]]
source = 'config.toml'
"#;
        let plan = plan_app_hook(metadata, "config.toml");
        let candidate = std::str::from_utf8(plan.edits[0].candidate.as_deref().unwrap()).unwrap();
        assert!(!candidate.contains("post_install"));
        assert_eq!(
            plan.report.files[0].operations,
            [
                "set_app_metadata_schema_v2",
                "remove_recursive_artifact_hook"
            ]
        );
    }

    fn plan_with_builtin_history(
        snapshot: &PresetSnapshot,
        logical: &str,
        old: &[u8],
        current: &[u8],
    ) -> PresetMigrationPlan {
        let baseline = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(logical, current.to_vec())
            .build();
        let hashes = BTreeMap::from([(logical.to_owned(), BTreeSet::from([sha256(old)]))]);
        plan_preset_migration(
            snapshot,
            "test",
            None,
            Some(PresetMigrationBaseline {
                current: &baseline,
                legacy_metadata_sha256: &hashes,
            }),
        )
    }

    #[test]
    fn exact_legacy_builtin_metadata_rebases_and_overlay_can_be_removed() {
        let logical = "app/demo/shine.toml";
        let old = b"dest = '~/.demo'\n";
        let current =
            b"metadata_schema_version = 2\ndest = '~/.demo'\n[permissions]\nschema_version = 1\n";

        let external = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/external")
            .file(logical, old.to_vec())
            .build();
        let update = plan_with_builtin_history(&external, logical, old, current);
        assert_eq!(
            update.edits[0].candidate.as_deref(),
            Some(current.as_slice())
        );
        assert_eq!(update.report.files[0].original_schema_version, Some(1));
        assert_eq!(update.report.files[0].candidate_schema_version, Some(2));
        let json = serde_json::to_string(&update.report).unwrap();
        assert!(!json.contains("/external"));
        assert!(!json.contains("dest ="));

        let overlay = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(logical, current.to_vec())
            .overlay_root("/overlay")
            .overlay_file(logical, old.to_vec())
            .build();
        let remove = plan_with_builtin_history(&overlay, logical, old, current);
        assert!(remove.edits[0].candidate.is_none());
        assert_eq!(
            remove.report.files[0].action,
            PresetMigrationActionV1::RemoveOverride
        );
    }

    const RELEASED_APP_SCRIPTS: [&str; 6] = [
        "build.ts",
        "remove.ts",
        "install.ts",
        "upgrade.ts",
        "generate.ts",
        "fallback.ts",
    ];
    const CURRENT_SCRIPTED_APP: &[u8] = br#"metadata_schema_version = 2
dest = '~/.demo'
post_install = { script = 'install.ts' }
post_upgrade = [{ command = 'echo' }, { script = 'upgrade.ts' }]
[artifact]
script = 'build.ts'
teardown = 'remove.ts'
[[files]]
source = 'config'
[files.generator]
script = 'generate.ts'
when_env = 'PRIMARY'
env = [{ source = 'PRIMARY', sensitivity = 'plain' }]
[files.generator.fallback]
script = 'fallback.ts'
when_env = 'SECONDARY'
env = [{ source = 'SECONDARY', sensitivity = 'plain' }]
"#;

    fn released_scripted_app_plan(
        active_bytes: impl Fn(&'static str) -> Option<&'static [u8]>,
    ) -> PresetMigrationPlan {
        let logical = "app/demo/shine.toml";
        let old = b"dest = '~/.demo'\n";
        let mut embedded = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(logical, CURRENT_SCRIPTED_APP.to_vec());
        let mut active = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/external")
            .file(logical, old.to_vec());
        for script in RELEASED_APP_SCRIPTS {
            let path = format!("app/demo/{script}");
            embedded = embedded.file(&path, script.as_bytes().to_vec());
            if let Some(bytes) = active_bytes(script) {
                active = active.file(path, bytes.to_vec());
            }
        }
        let hashes = BTreeMap::from([(logical.to_owned(), BTreeSet::from([sha256(old)]))]);
        plan_preset_migration(
            &active.build(),
            "test",
            None,
            Some(PresetMigrationBaseline {
                current: &embedded.build(),
                legacy_metadata_sha256: &hashes,
            }),
        )
    }

    #[test]
    fn matching_direct_app_scripts_allow_released_metadata_rebase() {
        let plan = released_scripted_app_plan(|script| Some(script.as_bytes()));
        assert_eq!(plan.edits.len(), 1);
        assert_eq!(
            plan.edits[0].operations,
            ["rebase_released_builtin_metadata"]
        );
        assert_eq!(
            plan.edits[0].candidate.as_deref(),
            Some(CURRENT_SCRIPTED_APP)
        );
    }

    #[test]
    fn changed_or_missing_direct_app_script_retains_structural_migration() {
        for affected in RELEASED_APP_SCRIPTS {
            for replacement in [Some(b"edited script".as_slice()), None] {
                let plan = released_scripted_app_plan(|script| {
                    if script == affected {
                        replacement
                    } else {
                        Some(script.as_bytes())
                    }
                });
                assert_eq!(plan.edits.len(), 1, "{affected}");
                assert_eq!(
                    plan.edits[0].operations,
                    ["set_app_metadata_schema_v2"],
                    "{affected}"
                );
                let candidate =
                    toml::from_slice::<toml::Value>(plan.edits[0].candidate.as_ref().unwrap())
                        .unwrap();
                assert_eq!(candidate["metadata_schema_version"].as_integer(), Some(2));
                assert!(candidate.get("artifact").is_none());
            }
        }
    }

    #[test]
    fn exact_legacy_sys_metadata_still_requires_manual_dispatcher_migration() {
        let logical = "sys/macos/shine.toml";
        let old = b"version = 1\n";
        let current = b"version = 2\n";
        let external = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/external")
            .file(logical, old.to_vec())
            .build();

        let plan = plan_with_builtin_history(&external, logical, old, current);

        assert!(plan.edits.is_empty());
        assert!(
            plan.report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "sys_v1_manual_migration_required" })
        );
    }
}
