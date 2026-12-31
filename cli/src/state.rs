use crate::colors;
use crate::config::{CURRENT_RUNTIME_SCHEMA_VERSION, Config};
use crate::config::{ConfigInput, ConfigTarget, RuntimeWriteGuard};
use crate::env::proxy::migration::Review;
use crate::output::escape_controls;
use anyhow::{Context, Result, bail, ensure};
use shine_core::runtime::{
    APP_OPERATION_JOURNAL_FILE, HeldLocks, RealHost, SHELL_OPERATION_JOURNAL_FILE,
    SYS_OPERATION_JOURNAL_FILE, check_migration_journal,
    secret_files::APP_SECRET_OPERATION_JOURNAL_FILE,
};
use std::path::{Path, PathBuf};

const UPDATE_CACHE_FILE: &str = "update-check.json";
pub(crate) const JOURNALS: [(&str, &str); 4] = [
    (APP_SECRET_OPERATION_JOURNAL_FILE, "app"),
    (APP_OPERATION_JOURNAL_FILE, "app"),
    (SHELL_OPERATION_JOURNAL_FILE, "shell"),
    (SYS_OPERATION_JOURNAL_FILE, "sys"),
];

pub async fn handle_migrate(config: &Config, dry_run: bool) -> Result<()> {
    migrate_with_workspace(config, None, dry_run, false, false).await
}

pub(crate) async fn migrate_with_workspace(
    config: &Config,
    workspace: Option<&Path>,
    dry_run: bool,
    convert_project_disables: bool,
    yes: bool,
) -> Result<()> {
    let schema_version = config.schema_version;
    if schema_version > CURRENT_RUNTIME_SCHEMA_VERSION {
        bail!(
            "runtime schema {} is newer than this shine supports ({})",
            schema_version,
            CURRENT_RUNTIME_SCHEMA_VERSION
        );
    }

    // The advisory cache cannot establish recovery readiness. Keep these observations
    // separate from the path and lock checks that decide whether edits can coexist.
    use shine_core::runtime::RecoveryCheck::{NoJournal, Ready};
    let prepared = MigrationPlan::prepare(config, workspace, convert_project_disables).await;
    let checks = crate::maintenance::recovery_checks(config).await;
    let domains = [
        checks.app_private,
        checks.app_files,
        checks.shell,
        checks.sys,
    ];
    if domains.iter().any(|c| *c != NoJournal) {
        crate::maintenance::print_recovery_checks(checks);
    }
    let mut plan = prepared?;
    plan.verify()?;
    for ((name, domain), check) in JOURNALS.into_iter().zip(domains) {
        ensure!(
            matches!(check, NoJournal | Ready),
            "Migration stopped to preserve recovery evidence. Review shine {domain} recover in the same runtime, then retry shine state migrate."
        );
        ensure!(
            ConfigInput::is_present(&config.shine_dir().join(name))? == (check == Ready),
            "Recovery evidence changed. Run shine state check and retry migration."
        );
    }
    if plan.review.evidence.is_some() {
        println!(
            "  Shine 2.x ignores proxy.disable. Apply only after backing up the runtime and project and retiring 2.x on every machine using this project."
        );
    } else if convert_project_disables && plan.selection.project.is_none() {
        println!("  No project configuration found. No project proxy rules to convert.");
    }
    for note in &plan.review.notices {
        println!("  {note}");
    }
    let upgrading = config.schema_version < CURRENT_RUNTIME_SCHEMA_VERSION;
    if upgrading {
        println!("{}", colors::bold("Migrating old runtime state"));
        crate::config::print_presets_note(config);
    }
    if let Some((cache, Some(_))) = &plan.cache {
        let action = format!("remove stale update cache {}", cache.declared().display());
        println!("{}", colors::dim("schema 1"));
        println!(
            "  {}{}",
            if dry_run { "[dry-run] " } else { "" },
            escape_controls(&action)
        );
    }
    if upgrading {
        println!("{}", colors::dim("schema 3"));
        let account = crate::core_runtime::account_runtime(config).await?;
        let os = crate::sys::detect_os_id().await?;
        if matches!(os.as_str(), "macos" | "arch" | "ubuntu" | "windows")
            && account.owns_sys_integration(&os).await?
        {
            plan.verify()?;
            crate::sys::migrate_profile(config, os, dry_run, yes).await?;
            plan.verify()?;
        }
    }
    if dry_run {
        for file in &plan.files {
            file.report(true);
        }
        if upgrading {
            println!(
                "\n{}",
                colors::dim(
                    "Dry run only. Repeat this command without --dry-run to apply these changes."
                )
            );
            return Ok(());
        }
    } else {
        plan.apply(|_| Ok(())).await?;
    }
    if upgrading {
        println!(
            "\n{}",
            colors::green(&format!(
                "Runtime config schema is now {CURRENT_RUNTIME_SCHEMA_VERSION}."
            ))
        );
    } else if !plan.files.iter().any(|file| file.edit.is_some()) {
        println!(
            "{}",
            colors::green(&format!(
                "Runtime config schema is already current ({CURRENT_RUNTIME_SCHEMA_VERSION})."
            ))
        );
    }
    Ok(())
}

pub fn pending_schema_warning(schema_version: u32) -> Option<String> {
    if schema_version >= CURRENT_RUNTIME_SCHEMA_VERSION {
        return None;
    }

    Some(format!(
        "Runtime config schema is behind: {schema_version} -> {CURRENT_RUNTIME_SCHEMA_VERSION}. Run `shine state migrate --dry-run` to inspect cleanup, then `shine state migrate`."
    ))
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    cwd: PathBuf,
    project: Option<PathBuf>,
    workspace: Option<PathBuf>,
}

impl Selection {
    fn capture(explicit: Option<&Path>) -> Result<Self> {
        let cwd = std::env::current_dir().context("resolving current directory")?;
        Ok(Self {
            project: crate::config::find_project_config(&cwd)?.map(|p| p.path),
            workspace: crate::env::workspace::find_workspace_optional(explicit)?,
            cwd,
        })
    }
}

// The update cache is disposable and may contain invalid UTF-8. Compare the
// bytes before unlinking it rather than parsing it as a configuration file.
fn cache_digest(path: &Path) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    if !ConfigInput::is_present(path)? {
        return Ok(None);
    }
    let mut file = crate::env::workspace::file_groups::platform::open_read(path)?;
    ensure!(file.metadata()?.is_file(), "invalid update cache");
    let mut hash = Sha256::new();
    use std::io::Read;
    let mut buffer = [0; 8192];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(Some(shine_core::digest::encode_sha256(
        &hash.finalize().into(),
    )))
}

// Only external edits need the lifecycle lock. The runtime's configuration
// and disposable cache are already reserved against new managed resources.
#[derive(Clone)]
struct MigrationProtection {
    app_lock: Option<crate::persist::OutputPath>,
    home: PathBuf,
    journals: Vec<Option<String>>,
}

impl MigrationProtection {
    fn capture(config: &Config, external: bool) -> Result<Self> {
        let root = config.shine_dir();
        let app_lock = external
            .then(|| crate::persist::OutputPath::new(root, &root.join("app-lifecycle.lock")))
            .transpose()?;
        let mut protection = Self {
            app_lock,
            home: config.home_dir.clone(),
            journals: Vec::new(),
        };
        for (name, domain) in JOURNALS {
            let digest = protection.observe(root, name, domain)?;
            protection.journals.push(digest);
        }
        Ok(protection)
    }

    fn observe(&self, root: &Path, name: &str, domain: &str) -> Result<Option<String>> {
        let path = root.join(name);
        let inspect = || -> Result<Option<String>> {
            if !ConfigInput::is_present(&path)? {
                return Ok(None);
            }
            ensure!(self.app_lock.is_none(), "pending transaction");
            let bytes = if name == APP_SECRET_OPERATION_JOURNAL_FILE {
                crate::apps::secret_files::recovery_journal(root)?
                    .context("private journal disappeared")?
            } else {
                zeroize::Zeroizing::new(
                    ConfigInput::capture_sync(&path)?
                        .contents
                        .context("journal disappeared")?
                        .into_bytes(),
                )
            };
            check_migration_journal(name, &bytes, |resource| {
                crate::persist::OutputPath::for_user(root, &self.home, resource)?;
                Ok(())
            })?;
            Ok(Some(shine_core::digest::sha256_hex(&bytes)))
        };
        inspect().map_err(|_| anyhow::anyhow!(
            "Migration stopped to preserve recovery files. Run `shine state check` and review `shine {domain} recover` in the same runtime before retrying."
        ))
    }

    fn verify(&self, root: &Path) -> Result<()> {
        if let Some(lock) = &self.app_lock {
            lock.verify()?;
            crate::persist::check_lock_file(&lock.resolved, "App lifecycle")?;
        }
        for ((name, domain), expected) in JOURNALS.into_iter().zip(&self.journals) {
            ensure!(
                self.observe(root, name, domain)? == *expected,
                "Recovery evidence changed. Run `shine state check` and preview migration again."
            );
        }
        Ok(())
    }
}

#[derive(Clone)]
struct MigrationPlan {
    selection: Selection,
    explicit: Option<PathBuf>,
    runtime: crate::lifecycle_plan::RuntimeDirectory,
    protection: Option<MigrationProtection>,
    review: std::sync::Arc<Review>,
    user_edit_root: Option<PathBuf>,
    cache: Option<(crate::persist::OutputPath, Option<String>)>,
    files: Vec<PlannedFile>,
}

impl MigrationPlan {
    async fn prepare(config: &Config, explicit: Option<&Path>, convert: bool) -> Result<Self> {
        let runtime = config.write_runtime()?;
        let selection = Selection::capture(explicit)?;
        let cache = if config.schema_version == 0 {
            let path = config.shine_dir().join(UPDATE_CACHE_FILE);
            Some((
                crate::persist::OutputPath::new(config.shine_dir(), &path)?,
                cache_digest(&path)?,
            ))
        } else {
            None
        };
        let mut files = Vec::new();
        let global = config.global_config_path();
        let mut user_edit_root = None;
        for (kind, path, schema) in [
            (RecipientFile::Config, selection.project.as_deref(), false),
            (
                RecipientFile::Workspace,
                selection.workspace.as_deref(),
                false,
            ),
            (RecipientFile::Config, Some(global.as_path()), true),
        ] {
            let Some(path) = path else { continue };
            let file = kind.prepare(config, path, schema).await.with_context(|| {
                format!(
                    "validating recipient migration in {}",
                    escape_controls(&path.display().to_string())
                )
            })?;
            if schema && let Some(loaded) = config.config_inputs.iter().find(|i| i.path == global) {
                ensure!(
                    loaded == &file.input,
                    "runtime configuration changed; retry migration"
                );
            }
            if schema && file.edit.is_some() {
                user_edit_root = Some(config.shine_dir().to_owned());
            }
            files.push(file);
        }
        // A custom workspace can also name a configuration or the cache via an alias.
        for (index, file) in files.iter().enumerate() {
            if file.input.contents.is_none() {
                continue;
            }
            for other in files[..index].iter().map(|f| f.input.path.as_path()).chain(
                cache
                    .iter()
                    .filter(|(_, digest)| digest.is_some())
                    .map(|(c, _)| c.declared()),
            ) {
                ensure!(
                    !same_file::is_same_file(other, &file.input.path)?,
                    "migration targets overlap; choose a separate workspace"
                );
            }
        }
        let review = if let Some(path) = &selection.project {
            let project = &mut files[0];
            let text = project
                .edit
                .as_ref()
                .map(|(_, text)| text.as_str())
                .or(project.input.contents.as_deref())
                .context("missing project input")?;
            let mut document = parse_migration_document(text, path)?;
            let review = Review::prepare(config, &mut document, convert)?;
            if review.evidence.is_some() {
                project.project_disables = true;
                project.edit = Some((config.config_target(path)?, document.to_string()));
            }
            review
        } else {
            Review::prepare(config, &mut toml_edit::DocumentMut::new(), false)?
        };
        let external = files
            .iter()
            .any(|file| file.edit.is_some() && file.input.path != global);
        let protection =
            (external || user_edit_root.is_some() || matches!(cache, Some((_, Some(_)))))
                .then(|| MigrationProtection::capture(config, external))
                .transpose()?;
        let plan = Self {
            selection,
            explicit: explicit.map(Path::to_owned),
            runtime,
            protection,
            review: std::sync::Arc::new(review),
            user_edit_root,
            cache,
            files,
        };
        plan.verify()?;
        Ok(plan)
    }

    fn verify(&self) -> Result<()> {
        self.runtime.verify()?;
        if let Some(protection) = &self.protection {
            protection.verify(self.runtime.resolved())?;
        }
        if let Some(proxy) = &self.review.evidence {
            proxy.verify()?;
        }
        // Restoring an interrupted switch requires the exact original user bytes.
        if let Some(root) = &self.user_edit_root {
            crate::git_pull::recovery::check_pending(root)?;
        }
        ensure!(
            Selection::capture(self.explicit.as_deref())? == self.selection,
            "migration selection changed; retry"
        );
        if let Some((cache, digest)) = &self.cache {
            cache.verify()?;
            ensure!(
                cache_digest(cache.declared())? == *digest,
                "update cache changed; retry migration"
            );
        }
        for file in &self.files {
            file.input.verify_sync()?;
            if let Some((target, _)) = &file.edit {
                target.verify()?;
            }
        }
        Ok(())
    }

    async fn apply(&mut self, mut checkpoint: impl FnMut(&Path) -> Result<()>) -> Result<()> {
        self.verify()?;
        let Some(protection) = &self.protection else {
            return Ok(());
        };
        let held = HeldLocks::default();
        let _app = if let Some(lock) = &protection.app_lock {
            let guard = held.acquire(&RealHost, &lock.resolved).await?;
            self.verify()?;
            Some(guard)
        } else {
            None
        };
        let _proxy = if let Some(proxy) = &self.review.evidence {
            let guard = held.acquire(&RealHost, &proxy.lock.resolved).await?;
            self.verify()?;
            Some(guard)
        } else {
            None
        };
        let guard = self.runtime.lock_config(&held).await?;
        self.verify()?;
        guard.verify()?;
        if let Some((cache, Some(_))) = self.cache.take() {
            std::fs::remove_file(&cache.resolved).with_context(|| {
                format!(
                    "removing {}",
                    escape_controls(&cache.declared().display().to_string())
                )
            })?;
            checkpoint(cache.declared())?;
        }
        // The last file merges the user's recipient edits and both schema fields.
        for index in 0..self.files.len() {
            if self.files[index].edit.is_none() {
                continue;
            }
            let expected = self.clone();
            let file = &mut self.files[index];
            file.publish(&guard, move || expected.verify()).await?;
            checkpoint(&file.input.path)?;
            file.report(false);
        }
        Ok(())
    }
}

#[derive(Clone)]
struct PlannedFile {
    project_disables: bool,
    input: ConfigInput,
    changes: RecipientChanges,
    kind: RecipientFile,
    edit: Option<(ConfigTarget, String)>,
}

impl PlannedFile {
    fn report(&self, preview: bool) {
        if self.edit.is_none() {
            return;
        }
        let kind = match self.kind {
            RecipientFile::Config if self.project_disables => {
                "recipient configuration and project proxy restrictions"
            }
            RecipientFile::Config => "recipient configuration",
            RecipientFile::Workspace => "workspace format and recipients",
        };
        let verb = if preview {
            "[dry-run] migrate"
        } else {
            "Migrated"
        };
        let path = escape_controls(&self.input.path.display().to_string());
        if !self.changes.changed {
            let change = if self.project_disables {
                "project proxy restrictions"
            } else {
                "runtime schema"
            };
            println!("{verb} {change} in {path}");
            return;
        }
        let count = self.changes.age_count;
        println!("{verb} {kind} in {path} ({count} age1se recipient(s) to age1tag)");
        if count > 0 {
            println!(
                "  Note: native tagged recipients let someone who knows the recipient test whether a ciphertext targets it."
            );
        }
    }

    async fn publish(
        &mut self,
        guard: &RuntimeWriteGuard,
        verify: impl Fn() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let Some((output, text)) = &self.edit else {
            return Ok(());
        };
        let bytes = text.as_bytes().to_vec();
        let input = self.input.clone();
        guard
            .bind(output)?
            .replace_checked(input, bytes, verify)
            .await
            .with_context(|| {
                format!(
                    "writing {}",
                    escape_controls(&self.input.path.display().to_string())
                )
            })?;
        self.input.contents = Some(text.clone());
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum RecipientFile {
    Config,
    Workspace,
}

#[derive(Clone, Debug, Default)]
struct RecipientChanges {
    changed: bool,
    age_count: usize,
}

impl RecipientFile {
    async fn prepare(self, config: &Config, path: &Path, global: bool) -> Result<PlannedFile> {
        let input = ConfigInput::capture(path).await?;
        ensure!(
            global || input.contents.is_some(),
            "recipient migration target disappeared; retry"
        );
        let mut document =
            parse_migration_document(input.contents.as_deref().unwrap_or_default(), path)?;
        let changes = match self {
            Self::Config => migrate_recipients(document.as_table_mut(), "gpg_key_id")?,
            Self::Workspace => {
                let changes = migrate_workspace_document(&mut document)?;
                crate::env::workspace::validate_migrated_workspace(path, &document)?;
                changes
            }
        };
        let record_schema = global
            && (config.schema_version < CURRENT_RUNTIME_SCHEMA_VERSION
                || config.last_cleared_schema_version != Some(CURRENT_RUNTIME_SCHEMA_VERSION));
        if record_schema {
            let version = i64::from(CURRENT_RUNTIME_SCHEMA_VERSION);
            ensure!(
                !document
                    .get("schema_version")
                    .and_then(toml_edit::Item::as_integer)
                    .is_some_and(|v| v > version),
                "runtime configuration changed to a newer schema; retry with a compatible Shine version"
            );
            set_version(&mut document, "schema_version", version);
            set_version(&mut document, "last_cleared_schema_version", version);
        }
        let edit = if changes.changed || record_schema {
            let target = match self {
                Self::Config => config.config_target(path)?,
                Self::Workspace => config.external_config_target(path)?,
            };
            Some((target, document.to_string()))
        } else {
            None
        };
        Ok(PlannedFile {
            project_disables: false,
            kind: self,
            input,
            changes,
            edit,
        })
    }
}

fn migrate_workspace_document(document: &mut toml_edit::DocumentMut) -> Result<RecipientChanges> {
    let version = document
        .get("version")
        .map(|value| {
            value
                .as_integer()
                .filter(|version| *version >= 0)
                .context("workspace version must be a nonnegative integer")
        })
        .transpose()?
        .unwrap_or(1);
    if version > 3 {
        bail!("workspace version {version} is newer than this shine supports (3)");
    }
    let mut changes = RecipientChanges::default();
    if let Some(env) = document.get_mut("env") {
        let env = env
            .as_table_like_mut()
            .context("workspace env must be a table")?;
        if let Some(encryption) = env.get_mut("encryption") {
            let table = encryption
                .as_table_like_mut()
                .context("workspace env.encryption must be a table")?;
            changes = migrate_recipients(table, "recipient")?;
        }
    }
    if version < 2 {
        set_version(document, "version", 2);
        changes.changed = true;
    }
    Ok(changes)
}

fn migrate_recipients(
    table: &mut dyn toml_edit::TableLike,
    legacy_key: &str,
) -> Result<RecipientChanges> {
    let gpg_changed = migrate_table_key(table, legacy_key, "gpg_recipients")?;
    if let Some(item) = table.get("gpg_recipients") {
        let recipients = item.as_array().context("gpg_recipients must be an array")?;
        if !recipients.iter().all(toml_edit::Value::is_str) {
            bail!("gpg_recipients entries must be strings");
        }
    }
    let age_count = migrate_age_recipients(table)?;
    Ok(RecipientChanges {
        changed: gpg_changed || age_count > 0,
        age_count,
    })
}

fn parse_migration_document(contents: &str, path: &Path) -> Result<toml_edit::DocumentMut> {
    // Parser errors retain source snippets and may echo values or duplicate keys.
    // Drop that chain, as environment-source parsing does, and keep only the file.
    contents.parse().map_err(|_| {
        anyhow::anyhow!(
            "invalid migration TOML syntax in {}",
            escape_controls(&path.display().to_string())
        )
    })
}

fn migrate_age_recipients(table: &mut dyn toml_edit::TableLike) -> Result<usize> {
    let Some(item) = table.get_mut("age_recipients") else {
        return Ok(0);
    };
    let recipients = item
        .as_array_mut()
        .context("age_recipients must be an array")?;
    let mut count = 0;
    for value in recipients.iter_mut() {
        let recipient = value
            .as_str()
            .context("age_recipients entries must be strings")?
            .trim();
        if recipient.starts_with("age1se1") {
            let tagged = crate::secret::secure_enclave_recipient_to_tag(recipient)?;
            let decor = value.decor().clone();
            *value = toml_edit::Value::from(tagged);
            *value.decor_mut() = decor;
            count += 1;
        }
    }
    Ok(count)
}

fn migrate_table_key(table: &mut dyn toml_edit::TableLike, old: &str, new: &str) -> Result<bool> {
    let Some(old_item) = table.get(old) else {
        return Ok(false);
    };
    if table.contains_key(new) {
        bail!("configuration contains both {old} and {new}; resolve the conflict before migrating");
    }
    let recipient = old_item
        .as_str()
        .context("legacy GPG recipient must be a string")?
        .to_owned();
    let key_decor = table.key(old).map(|key| key.leaf_decor().clone());
    let decor = old_item.as_value().map(|value| value.decor().clone());
    table.remove(old);
    let mut recipients = toml_edit::Array::new();
    recipients.push(recipient);
    table.insert(
        new,
        toml_edit::Item::Value(toml_edit::Value::Array(recipients)),
    );
    if let (Some(decor), Some(value)) = (
        decor,
        table.get_mut(new).and_then(toml_edit::Item::as_value_mut),
    ) {
        *value.decor_mut() = decor;
    }
    if let (Some(decor), Some(mut key)) = (key_decor, table.key_mut(new)) {
        *key.leaf_decor_mut() = decor;
    }
    Ok(true)
}

fn set_version(document: &mut toml_edit::DocumentMut, key: &str, version: i64) {
    let mut value = toml_edit::Value::from(version);
    if let Some(old) = document.get(key).and_then(toml_edit::Item::as_value) {
        if old.as_integer() == Some(version) {
            return;
        }
        *value.decor_mut() = old.decor().clone();
    }
    document[key] = toml_edit::Item::Value(value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::fs;

    const LEGACY_RECIPIENT: &str =
        "age1se1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwg5dz2dp";
    const TAGGED_RECIPIENT: &str =
        "age1tag1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwgc25f05";

    async fn make_temp_dir() -> std::path::PathBuf {
        let dir = crate::test_support::make_temp_dir("shine-state-migrate").await;
        migration_defaults(&dir);
        dir
    }

    fn migration_defaults(dir: &Path) {
        // Project and Workspace discovery walk upward independently.
        std::fs::write(dir.join("shine.config.toml"), "").unwrap();
        std::fs::write(dir.join("shine.workspace.toml"), "version=2\n").unwrap();
    }

    #[allow(clippy::await_holding_lock)]
    async fn migrate_in_fixture(config: &Config, dry_run: bool) {
        // Migration discovers projects from cwd even when config is explicitly supplied.
        let _guard = crate::test_support::env_lock();
        std::env::set_current_dir(config.shine_dir()).unwrap();
        handle_migrate(config, dry_run).await.unwrap();
    }

    async fn assert_schema_recorded(path: &Path) {
        let content = fs::read_to_string(path).await.unwrap();
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        for key in ["schema_version", "last_cleared_schema_version"] {
            assert_eq!(
                parsed[key].as_integer(),
                Some(CURRENT_RUNTIME_SCHEMA_VERSION.into()),
                "{key}"
            );
        }
    }

    async fn assert_workspace_current(config: &Config, path: &Path, expected: &str) {
        let file = RecipientFile::Workspace
            .prepare(config, path, false)
            .await
            .unwrap();
        assert_eq!(file.changes.age_count, 0);
        assert!(!file.changes.changed);
        assert!(file.edit.is_none());
        migrate_in_fixture(config, false).await;
        assert_eq!(fs::read_to_string(path).await.unwrap(), expected);
    }

    #[tokio::test]
    async fn migration_document_readers_do_not_retain_source_in_errors() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        let path = config.config_path();
        for contents in [
            "[env]\nTOKEN = \"PRIVATE_MIGRATION_CANARY_UNCLOSED\n",
            "PRIVATE_MIGRATION_CANARY_KEY = 1\nPRIVATE_MIGRATION_CANARY_KEY = 2\n",
        ] {
            fs::write(path, contents).await.unwrap();
            for (kind, global) in [
                (RecipientFile::Config, false),
                (RecipientFile::Workspace, false),
                (RecipientFile::Config, true),
            ] {
                let error = kind.prepare(&config, path, global).await.err().unwrap();
                // Check the complete retained chain and Debug, not just the outer
                // context: anyhow prints the parser's source snippet on CLI failure.
                for diagnostic in [format!("{error:#}"), format!("{error:?}")] {
                    assert!(diagnostic.contains("invalid migration TOML syntax"));
                    assert!(diagnostic.contains("config.toml"));
                    assert!(
                        !diagnostic.contains("PRIVATE_MIGRATION_CANARY"),
                        "{diagnostic}"
                    );
                    assert!(!diagnostic.contains("TOKEN ="), "{diagnostic}");
                }
            }
            assert_eq!(fs::read_to_string(path).await.unwrap(), contents);
        }
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn workspace_migration_readers_validate_table_shapes_without_changing_valid_inputs() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.last_cleared_schema_version = Some(CURRENT_RUNTIME_SCHEMA_VERSION);
        let path = dir.join("shine.workspace.toml");
        for (contents, field) in [
            ("version=2\nenv=1\n", "env"),
            ("version=2\nenv=[]\n", "env"),
            ("version=2\n[[env]]\n", "env"),
            ("version=2\n[env]\nencryption=1\n", "env.encryption"),
            ("version=2\n[env]\nencryption=[]\n", "env.encryption"),
            ("version=2\n[[env.encryption]]\n", "env.encryption"),
        ] {
            fs::write(&path, contents).await.unwrap();
            let error = RecipientFile::Workspace
                .prepare(&config, &path, false)
                .await
                .err()
                .unwrap();
            assert!(
                error
                    .to_string()
                    .contains(&format!("workspace {field} must be a table"))
            );
            assert_eq!(fs::read_to_string(&path).await.unwrap(), contents);
        }
        for contents in ["version=-1\n", "version='current'\n", "version=4\n"] {
            fs::write(&path, contents).await.unwrap();
            assert!(
                RecipientFile::Workspace
                    .prepare(&config, &path, false)
                    .await
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&path).await.unwrap(), contents);
        }
        for contents in [
            "version=2\n",
            "version=2\n[env.encryption]\n",
            "version=2\nenv={ encryption={} }\n",
        ] {
            fs::write(&path, contents).await.unwrap();
            assert_workspace_current(&config, &path, contents).await;
        }
        assert!(!dir.join("config-write.lock").exists());
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn runtime_schema_save_preserves_current_raw_env_without_expanding_defaults() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        fs::write(config.config_path(), "# latest user edit\ncustom_field = 'keep'\n[env]\nTOKEN = { value = 'latest', description = 'keep' }\n").await.unwrap();
        migrate_in_fixture(&config, false).await;
        let text = fs::read_to_string(config.config_path()).await.unwrap();
        assert!(text.contains("# latest user edit"));
        let table: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(table["env"].as_table().unwrap().len(), 1);
        assert_eq!(table["env"]["TOKEN"]["value"].as_str(), Some("latest"));
        assert_eq!(table["env"]["TOKEN"]["description"].as_str(), Some("keep"));
        assert_eq!(table["custom_field"].as_str(), Some("keep"));
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn pending_schema_warning_reports_old_schema() {
        let warning = pending_schema_warning(0).unwrap();
        assert!(warning.contains("0 -> 3"));
        assert!(pending_schema_warning(CURRENT_RUNTIME_SCHEMA_VERSION).is_none());
    }

    #[tokio::test]
    async fn f16_migration_interrupt_and_retry_at_every_publication() {
        const PHASE: &str = "SHINE_TEST_MIGRATION_STOP";
        if let Ok(stop) = std::env::var(PHASE) {
            let config = Config::load_global_runtime_for_dry_run().await.unwrap();
            let mut plan = MigrationPlan::prepare(&config, None, false).await.unwrap();
            let result = plan
                .apply(|path| {
                    let probe = std::fs::File::options()
                        .read(true)
                        .write(true)
                        .open(config.shine_dir().join("config-write.lock"))?;
                    assert!(
                        matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
                        "{path:?}"
                    );
                    if path.ends_with(&stop) {
                        if std::env::var_os("SHINE_TEST_MIGRATION_ERROR").is_some() {
                            bail!("injected migration failure");
                        }
                        std::process::exit(73);
                    }
                    Ok(())
                })
                .await;
            if stop == "finish" {
                result.unwrap();
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "injected migration failure"
                );
            }
            return;
        }
        for inject_error in [false, true] {
            for (index, phase) in [
                UPDATE_CACHE_FILE,
                "shine.config.toml",
                "shine.workspace.toml",
                "config.toml",
            ]
            .iter()
            .enumerate()
            {
                let dir = make_temp_dir().await;
                let state = dir.join("state");
                std::fs::create_dir(&state).unwrap();
                let user = state.join("config.toml");
                let project = dir.join("shine.config.toml");
                let workspace = dir.join("shine.workspace.toml");
                let original = "schema_version=0\ngpg_key_id='user'\n";
                std::fs::write(&user, original).unwrap();
                std::fs::write(state.join(UPDATE_CACHE_FILE), [0xff]).unwrap();
                std::fs::write(&project, "gpg_key_id='project'\n").unwrap();
                std::fs::write(
                    &workspace,
                    "version=1\n[env.encryption]\nrecipient='workspace'\n",
                )
                .unwrap();
                let run = |stop: &str| {
                    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                    cmd.env_remove("SHINE_TEST_MIGRATION_ERROR");
                    if inject_error {
                        cmd.env("SHINE_TEST_MIGRATION_ERROR", "1");
                    }
                    cmd.arg("f16_migration_interrupt_and_retry_at_every_publication")
                        .current_dir(&dir)
                        .env("SHINE_CONFIG_DIR", &state)
                        .env_remove("SHINE_PRESETS")
                        .env("HOME", &dir)
                        .env("USERPROFILE", &dir)
                        .env(PHASE, stop)
                        .output()
                        .unwrap()
                };
                let interrupted = run(phase);
                assert_eq!(
                    interrupted.status.code(),
                    Some(if inject_error { 0 } else { 73 }),
                    "{interrupted:?}"
                );
                assert!(!state.join(UPDATE_CACHE_FILE).exists());
                for (path, done) in [
                    (&project, index >= 1),
                    (&workspace, index >= 2),
                    (&user, index >= 3),
                ] {
                    let text = std::fs::read_to_string(path).unwrap();
                    assert_eq!(text.contains("gpg_recipients"), done, "{phase} {path:?}");
                }
                if index < 3 {
                    assert_eq!(std::fs::read_to_string(&user).unwrap(), original);
                }
                let edited = std::fs::read_to_string(&project).unwrap() + "# new personal edit\n";
                std::fs::write(&project, &edited).unwrap();
                let retry = run("finish");
                assert!(retry.status.success(), "{retry:?}");
                assert_schema_recorded(&user).await;
                for path in [&user, &project, &workspace] {
                    assert!(
                        std::fs::read_to_string(path)
                            .unwrap()
                            .contains("gpg_recipients")
                    );
                }
                assert!(
                    std::fs::read_to_string(&project)
                        .unwrap()
                        .contains("# new personal edit")
                );
                if index >= 1 {
                    assert_eq!(std::fs::read_to_string(&project).unwrap(), edited);
                }
                std::fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn f18_migration_preserves_uncertain_journals_before_cleanup() {
        let root = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        let check_parent = migration_scope(&root);
        let mut config = Config::new_for_test(&root);
        config.schema_version = 0;
        let cache = root.join(UPDATE_CACHE_FILE);
        std::fs::write(&cache, "keep").unwrap();
        for (name, domain) in [
            ("app-secret-operation.json", "app"),
            ("app-operation-journal.toml", "app"),
            ("shell-operation-journal.toml", "shell"),
            ("sys-operation-journal.toml", "sys"),
        ] {
            let path = root.join(name);
            let damaged = "PRIVATE_CANARY = [bad]";
            std::fs::write(&path, damaged).unwrap();
            for preview in [true, false] {
                let err = handle_migrate(&config, preview).await.unwrap_err();
                let text = format!("{err:#}");
                assert!(text.contains(&format!("shine {domain} recover")), "{text}");
                assert!(!text.contains("PRIVATE_CANARY"));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
                assert_eq!(std::fs::read_to_string(&cache).unwrap(), "keep");
                assert!(!config.config_path().exists());
                assert!(!root.join("config-write.lock").exists());
            }
            std::fs::remove_file(path).unwrap();
        }
        check_parent();
        drop(env);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn migration_scope(root: &Path) -> impl Fn() + use<> {
        let project = root.join("shine.config.toml");
        let workspace = root.join("shine.workspace.toml");
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(&project, "gpg_key_id='parent'\n").unwrap();
        std::fs::write(&workspace, "version=1\n").unwrap();
        migration_defaults(&work);
        std::env::set_current_dir(&work).unwrap();
        move || {
            assert_eq!(
                std::fs::read_to_string(&project).unwrap(),
                "gpg_key_id='parent'\n"
            );
            assert_eq!(std::fs::read_to_string(&workspace).unwrap(), "version=1\n");
        }
    }

    #[tokio::test]
    async fn f18_migration_rechecks_existing_journal_bytes_after_cache_cleanup() {
        use std::io::Write;

        let root = make_temp_dir().await.canonicalize().unwrap();
        let env = crate::test_support::env_lock();
        let check_parent = migration_scope(&root);
        let state = root.join("state");
        std::fs::create_dir(&state).unwrap();
        let mut config = Config::new_for_test(&state);
        config.schema_version = 0;
        let original = "schema_version=0\ngpg_key_id='alice'\n";
        let user = config.config_path();
        let cache = state.join(UPDATE_CACHE_FILE);
        let journal = state.join(APP_OPERATION_JOURNAL_FILE);
        let destination = root.join("managed");
        let evidence = crate::test_support::ordinary_creation_journal(&destination);
        std::fs::write(user, original).unwrap();
        std::fs::write(&cache, "old").unwrap();
        std::fs::write(&destination, "owned").unwrap();
        std::fs::write(&journal, &evidence).unwrap();

        // The journal stays valid and independent. Only its original bytes change.
        let comment = "\n# refreshed after cleanup\n";
        let mut plan = MigrationPlan::prepare(&config, None, false).await.unwrap();
        let error = plan
            .apply(|path| {
                assert_eq!(path, cache);
                assert!(!cache.exists());
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&journal)?
                    .write_all(comment.as_bytes())?;
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("Recovery evidence changed"),
            "{error:#}"
        );
        let refreshed = evidence + comment;
        assert_eq!(std::fs::read_to_string(user).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&journal).unwrap(), refreshed);
        handle_migrate(&config, true).await.unwrap();
        assert_eq!(std::fs::read_to_string(user).unwrap(), original);
        handle_migrate(&config, false).await.unwrap();
        assert_schema_recorded(user).await;
        assert!(
            std::fs::read_to_string(user)
                .unwrap()
                .contains("gpg_recipients")
        );
        assert_eq!(std::fs::read_to_string(journal).unwrap(), refreshed);
        assert_eq!(std::fs::read_to_string(destination).unwrap(), "owned");
        assert!(!cache.exists());
        check_parent();
        drop(env);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f18_project_conversion_rechecks_the_proxy_snapshot_and_holds_all_three_locks() {
        let root = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        let check_parent = migration_scope(&root);
        let config = crate::env::proxy::migration::bound_fixture(&root);
        let project = std::env::current_dir().unwrap().join("shine.config.toml");
        let original = "gpg_key_id='old'\nenv_proxy=[{command='demo',with=['KEY'],enabled=false}]\nproxy.disable=['other'] # keep\n";
        std::fs::write(&project, original).unwrap();
        let manifest = root.join("proxy-manifest.toml");
        let locks = [
            "app-lifecycle.lock",
            "proxy-lifecycle.lock",
            "config-write.lock",
        ];
        for (index, lock) in locks.iter().enumerate() {
            let blocker = crate::persist::RegistryWrite::acquire(&root, lock)
                .await
                .unwrap();
            let mut plan = MigrationPlan::prepare(&config, None, true).await.unwrap();
            assert!(plan.review.evidence.is_some());
            let pending = plan.apply(|_| Ok(()));
            tokio::pin!(pending);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
                    .await
                    .is_err()
            );
            for later in &locks[index + 1..] {
                assert!(!root.join(later).exists());
            }
            let text = std::fs::read_to_string(&manifest).unwrap();
            std::fs::write(&manifest, format!("# refreshed\n{text}")).unwrap();
            drop(blocker);
            assert!(
                pending
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("Proxy installation changed")
            );
            assert_eq!(std::fs::read_to_string(&project).unwrap(), original);
        }
        let mut plan = MigrationPlan::prepare(&config, None, true).await.unwrap();
        let mut writes = Vec::new();
        plan.apply(|path| {
            for lock in locks {
                let file = std::fs::File::options()
                    .read(true)
                    .write(true)
                    .open(root.join(lock))?;
                assert!(matches!(
                    file.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
            }
            writes.push(path.to_owned());
            Ok(())
        })
        .await
        .unwrap();
        check_parent();
        assert_eq!(writes, [project.clone(), config.global_config_path()]);
        let text = std::fs::read_to_string(&project).unwrap();
        assert!(text.contains("# keep") && text.contains("gpg_recipients"));
        let doc: toml::Table = toml::from_str(&text).unwrap();
        assert!(!doc.contains_key("env_proxy"));
        assert_eq!(doc["proxy"]["disable"][1].as_str(), Some("demo"));
        drop(plan);
        drop(env);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f18_migration_rechecks_journals_after_each_lock_wait() {
        let root = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        let check_parent = migration_scope(&root);
        let mut config = Config::new_for_test(&root);
        config.schema_version = 0;
        let workspace = root.join("custom.toml");
        let original = "version=1\n[env]\nfiles=['base.toml']\n";
        std::fs::write(&workspace, original).unwrap();
        let cache = root.join(UPDATE_CACHE_FILE);
        std::fs::write(&cache, "keep").unwrap();
        for lock in ["app-lifecycle.lock", "config-write.lock"] {
            let blocker = crate::persist::RegistryWrite::acquire(&root, lock)
                .await
                .unwrap();
            let mut plan = MigrationPlan::prepare(&config, Some(&workspace), false)
                .await
                .unwrap();
            let pending = plan.apply(|_| Ok(()));
            tokio::pin!(pending);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
                    .await
                    .is_err()
            );
            if lock == "app-lifecycle.lock" {
                assert!(!root.join("config-write.lock").exists());
            }
            let journal = root.join("shell-operation-journal.toml");
            std::fs::write(&journal, "pending").unwrap();
            drop(blocker);
            let error = pending.await.unwrap_err();
            assert!(format!("{error:#}").contains("shine shell recover"));
            assert_eq!(std::fs::read_to_string(&workspace).unwrap(), original);
            assert_eq!(std::fs::read_to_string(&cache).unwrap(), "keep");
            assert!(!config.config_path().exists());
            std::fs::remove_file(journal).unwrap();
        }
        migrate_with_workspace(&config, Some(&workspace), false, false, false)
            .await
            .unwrap();
        assert_ne!(std::fs::read_to_string(workspace).unwrap(), original);
        check_parent();
        assert_schema_recorded(config.config_path()).await;
        drop(env);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn f16_workspace_only_migration_serializes_but_preview_and_noop_do_not() {
        let root = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        std::env::set_current_dir(&root).unwrap();
        let state = root.join("state");
        std::fs::create_dir(&state).unwrap();
        let user = "schema_version=2\nlast_cleared_schema_version=2\n";
        std::fs::write(state.join("config.toml"), user).unwrap();
        let mut config = Config::new_for_test(&state);
        config.schema_version = CURRENT_RUNTIME_SCHEMA_VERSION;
        config.last_cleared_schema_version = Some(CURRENT_RUNTIME_SCHEMA_VERSION);
        let workspace = root.join("custom.toml");
        let original = "version=1\n[env]\nfiles=['base.toml']\n";
        std::fs::write(&workspace, original).unwrap();
        let run =
            |preview| migrate_with_workspace(&config, Some(&workspace), preview, false, false);
        run(true).await.unwrap();
        let app_lock = state.join("app-lifecycle.lock");
        assert!(!app_lock.exists());
        std::fs::create_dir(&app_lock).unwrap();
        for preview in [true, false] {
            assert!(run(preview).await.is_err());
            assert_eq!(std::fs::read_to_string(&workspace).unwrap(), original);
        }
        std::fs::remove_dir(&app_lock).unwrap();
        assert!(!state.join("config-write.lock").exists());
        let blocker = crate::config::lock_runtime(&state).await.unwrap();
        let error = run(false).await.unwrap_err();
        assert!(format!("{error:#}").contains("timed out"));
        assert_eq!(std::fs::read_to_string(&workspace).unwrap(), original);
        drop(blocker);
        run(false).await.unwrap();
        assert_ne!(std::fs::read_to_string(&workspace).unwrap(), original);
        let journal = state.join("sys-operation-journal.toml");
        std::fs::write(&journal, "pending").unwrap();
        let blocker = crate::config::lock_runtime(&state).await.unwrap();
        for dry in [true, false] {
            assert!(
                run(dry)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("shine sys recover")
            );
        }
        assert_eq!(std::fs::read_to_string(journal).unwrap(), "pending");
        assert_eq!(std::fs::read_to_string(config.config_path()).unwrap(), user);
        drop((blocker, env));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_migration_rechecks_completed_and_pending_files_and_selection() {
        let dir = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        let state = dir.join("state");
        let nested = dir.join("nested");
        std::fs::create_dir(&state).unwrap();
        std::fs::create_dir(&nested).unwrap();
        std::env::set_current_dir(&nested).unwrap();
        let mut config = Config::new_for_test(&state);
        config.schema_version = 0;
        let user = "schema_version=0\n";
        let project = dir.join("shine.config.toml");
        let workspace = dir.join("shine.workspace.toml");
        let cache = state.join(UPDATE_CACHE_FILE);
        std::fs::write(config.config_path(), user).unwrap();
        for change in [
            &project,
            &workspace,
            &nested.join("shine.workspace.toml"),
            &nested.join("shine.config.toml"),
        ] {
            std::fs::write(&project, "gpg_key_id='old'\n").unwrap();
            std::fs::write(&workspace, "version=1\n").unwrap();
            let mut plan = MigrationPlan::prepare(&config, None, false).await.unwrap();
            let result = plan
                .apply(|path| {
                    assert!(same_file::is_same_file(path, &project)?);
                    std::fs::write(change, "# concurrent\n")?;
                    Ok(())
                })
                .await;
            assert!(result.is_err());
            assert_eq!(std::fs::read_to_string(change).unwrap(), "# concurrent\n");
            assert_eq!(std::fs::read_to_string(config.config_path()).unwrap(), user);
            std::fs::remove_file(change).unwrap();
        }
        let mut plan = MigrationPlan::prepare(&config, None, false).await.unwrap();
        std::fs::write(&cache, "refreshed").unwrap();
        assert!(plan.apply(|_| Ok(())).await.is_err());
        assert_eq!(std::fs::read_to_string(cache).unwrap(), "refreshed");
        drop(env);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn f16_migration_rechecks_switch_only_when_user_configuration_will_change() {
        let dir = make_temp_dir().await;
        let env = crate::test_support::env_lock();
        std::env::set_current_dir(&dir).unwrap();
        let mut config = Config::new_for_test(&dir);
        config.schema_version = 0;
        let cache = dir.join(UPDATE_CACHE_FILE);
        let project = dir.join("shine.config.toml");
        let journal = dir.join(".shine-overlay-clone-switch.json");
        std::fs::write(config.config_path(), "schema_version=0\n").unwrap();
        std::fs::write(&cache, "keep").unwrap();
        std::fs::write(&project, "gpg_key_id='alice'\n").unwrap();
        let mut plan = MigrationPlan::prepare(&config, None, false).await.unwrap();
        std::fs::write(&journal, "pending").unwrap();
        let error = plan.apply(|_| Ok(())).await.unwrap_err();
        assert!(format!("{error:#}").contains("shine preset pull"));
        assert_eq!(std::fs::read_to_string(&cache).unwrap(), "keep");
        assert_eq!(
            std::fs::read_to_string(&project).unwrap(),
            "gpg_key_id='alice'\n"
        );
        assert!(!dir.join(".shine.config.toml.shine.lock").exists());

        // A switch has no dependency on a project-only edit.
        std::fs::remove_file(&journal).unwrap();
        config.schema_version = CURRENT_RUNTIME_SCHEMA_VERSION;
        config.last_cleared_schema_version = Some(CURRENT_RUNTIME_SCHEMA_VERSION);
        let current = "schema_version=2\nlast_cleared_schema_version=2\n";
        std::fs::write(config.config_path(), current).unwrap();
        std::fs::write(&journal, "pending").unwrap();
        handle_migrate(&config, false).await.unwrap();
        assert!(
            std::fs::read_to_string(project)
                .unwrap()
                .contains("gpg_recipients")
        );
        assert_eq!(
            std::fs::read_to_string(config.config_path()).unwrap(),
            current
        );
        assert_eq!(std::fs::read_to_string(journal).unwrap(), "pending");
        assert!(dir.join("config-write.lock").is_file());
        assert!(!dir.join(".shine.config.toml.shine.lock").exists());
        assert!(!dir.join(".config.toml.shine.lock").exists());
        drop(env);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn f16_migration_rejects_stale_user_settings_before_cache_cleanup() {
        let dir = make_temp_dir().await;
        let _env = crate::test_support::env_lock();
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", &dir) };
        std::env::set_current_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "schema_version=0\n").await.unwrap();
        let config = Config::load_global_runtime_for_dry_run().await.unwrap();
        let edit = "schema_version=2\n# intervening edit\n";
        fs::write(&path, edit).await.unwrap();
        fs::write(dir.join(UPDATE_CACHE_FILE), "keep")
            .await
            .unwrap();
        assert!(handle_migrate(&config, false).await.is_err());
        assert_eq!(fs::read_to_string(path).await.unwrap(), edit);
        assert!(dir.join(UPDATE_CACHE_FILE).is_file());
        drop(_env);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn migrate_removes_only_update_cache_and_records_schema() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.schema_version = 0;
        fs::write(dir.join(UPDATE_CACHE_FILE), b"stale")
            .await
            .unwrap();

        let retained_dirs = ["rendered", "bin", "presets"];
        for name in retained_dirs {
            fs::create_dir_all(dir.join(name)).await.unwrap();
        }
        let manifest = dir.join("app-manifest.toml");
        fs::write(&manifest, b"entries = []").await.unwrap();

        migrate_in_fixture(&config, false).await;

        assert!(!dir.join(UPDATE_CACHE_FILE).exists());
        for name in retained_dirs {
            assert!(dir.join(name).is_dir(), "{name}");
        }
        assert_eq!(fs::read(manifest).await.unwrap(), b"entries = []");
        assert_schema_recorded(config.config_path()).await;

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn migrate_converts_legacy_gpg_recipient_to_a_list() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.schema_version = 1;
        fs::write(
            config.config_path(),
            "# team encryption key\ngpg_key_id = \"alice@example.com\"\n",
        )
        .await
        .unwrap();

        migrate_in_fixture(&config, false).await;

        let content = fs::read_to_string(config.config_path()).await.unwrap();
        assert!(!content.contains("gpg_key_id"));
        assert!(content.contains("# team encryption key"));
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        assert_eq!(
            parsed["gpg_recipients"].as_array().unwrap(),
            &[toml::Value::String("alice@example.com".to_string())]
        );
        assert_eq!(
            parsed["schema_version"].as_integer(),
            Some(CURRENT_RUNTIME_SCHEMA_VERSION.into())
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn workspace_migration_converts_legacy_recipient() {
        let dir = make_temp_dir().await;
        let workspace = dir.join("shine.workspace.toml");
        fs::write(
            &workspace,
            format!(
                "version = 2\n[env.encryption]\n# deployment key\nrecipient = \"alice@example.com\"\nage_recipients = [\"{LEGACY_RECIPIENT}\"]\n"
            ),
        )
        .await
        .unwrap();

        migrate_in_fixture(&Config::new_for_test(&dir), false).await;

        let content = fs::read_to_string(&workspace).await.unwrap();
        assert!(!content.contains("recipient ="));
        assert!(content.contains("# deployment key"));
        assert!(content.contains("gpg_recipients = [\"alice@example.com\"]"));
        assert!(content.contains(TAGGED_RECIPIENT));
        assert!(content.contains("version = 2"));
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn workspace_migration_handles_inline_recipient_tables() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.last_cleared_schema_version = Some(CURRENT_RUNTIME_SCHEMA_VERSION);
        let workspace = dir.join("shine.workspace.toml");
        for (env, has_gpg) in [
            (
                format!(
                    "[env]\nfiles=['env.toml']\nencryption={{ recipient='alice', age_recipients=['{LEGACY_RECIPIENT}'] }}"
                ),
                true,
            ),
            (
                format!(
                    "env={{ files=['env.toml'], encryption={{ age_recipients=['{LEGACY_RECIPIENT}'] }} }}"
                ),
                false,
            ),
        ] {
            fs::write(&workspace, format!("version=2\n{env} # keep\n"))
                .await
                .unwrap();
            let file = RecipientFile::Workspace
                .prepare(&config, &workspace, false)
                .await
                .unwrap();
            assert_eq!(file.changes.age_count, 1);
            assert!(file.changes.changed);
            migrate_in_fixture(&config, false).await;
            let content = fs::read_to_string(&workspace).await.unwrap();
            let parsed: toml::Table = toml::from_str(&content).unwrap();
            let encryption = parsed["env"]["encryption"].as_table().unwrap();
            assert!(!encryption.contains_key("recipient"));
            if has_gpg {
                assert_eq!(encryption["gpg_recipients"][0].as_str(), Some("alice"));
            }
            assert_eq!(
                encryption["age_recipients"][0].as_str(),
                Some(TAGGED_RECIPIENT)
            );
            assert_eq!(parsed["env"]["files"][0].as_str(), Some("env.toml"));
            assert!(content.contains("# keep"));
            assert_workspace_current(&config, &workspace, &content).await;
        }
        let conflict = "version=2\n[env]\nencryption={recipient='old',gpg_recipients=['new']}\n";
        fs::write(&workspace, conflict).await.unwrap();
        let error = RecipientFile::Workspace
            .prepare(&config, &workspace, false)
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("resolve the conflict"));
        assert_eq!(fs::read_to_string(&workspace).await.unwrap(), conflict);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn migration_converts_secure_enclave_recipients_in_place() {
        let dir = make_temp_dir().await;
        let config_path = dir.join("config.toml");
        fs::write(
            &config_path,
            format!("# team recipients\nage_recipients = [\n  \"{LEGACY_RECIPIENT}\", # Touch ID\n  \"age1phone1example\",\n]\n"),
        )
        .await
        .unwrap();

        migrate_in_fixture(&Config::new_for_test(&dir), false).await;

        let content = fs::read_to_string(&config_path).await.unwrap();
        assert!(content.contains(TAGGED_RECIPIENT));
        assert!(content.contains("# Touch ID"));
        assert!(content.contains("age1phone1example"));
        assert!(!content.contains(LEGACY_RECIPIENT));
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn migration_recognizes_padded_legacy_age_recipients() {
        let dir = make_temp_dir().await;
        let path = dir.join("config.toml");
        let original = format!(
            "age_recipients = [\n  ' {LEGACY_RECIPIENT}', # leading\n  '{LEGACY_RECIPIENT} ', # trailing\n  ' other ', # untouched\n]\n"
        );
        fs::write(&path, &original).await.unwrap();
        let config = Config::new_for_test(&dir);
        let prepare = || RecipientFile::Config.prepare(&config, &path, true);
        assert_eq!(prepare().await.unwrap().changes.age_count, 2);
        assert_eq!(fs::read_to_string(&path).await.unwrap(), original);
        migrate_in_fixture(&config, false).await;
        let text = fs::read_to_string(&path).await.unwrap();
        assert_eq!(text.matches(TAGGED_RECIPIENT).count(), 2);
        assert!(text.contains("# leading") && text.contains("# trailing"));
        assert!(text.contains("' other ', # untouched"));
        assert!(!prepare().await.unwrap().changes.changed);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn invalid_secure_enclave_recipient_leaves_file_unchanged() {
        let dir = make_temp_dir().await;
        let config_path = dir.join("config.toml");
        let original = "age_recipients = [\"age1se1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwg5dz2dp\", \"age1se1invalid\"]\n";
        fs::write(&config_path, original).await.unwrap();

        assert!(
            RecipientFile::Config
                .prepare(&Config::new_for_test(&dir), &config_path, true)
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(&config_path).await.unwrap(), original);
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn invalid_project_recipient_prevents_any_config_write() {
        let _lock = crate::test_support::env_lock();
        let original_dir = std::env::current_dir().unwrap();
        let dir = make_temp_dir().await;
        let project_dir = dir.join("project");
        fs::create_dir_all(&project_dir).await.unwrap();
        let config = Config::new_for_test(&dir);
        let global_original =
            format!("schema_version = 2\nage_recipients = [\"{LEGACY_RECIPIENT}\"]\n");
        fs::write(config.config_path(), &global_original)
            .await
            .unwrap();
        fs::write(
            project_dir.join("shine.config.toml"),
            "age_recipients = [\"age1se1invalid\"]\n",
        )
        .await
        .unwrap();
        std::env::set_current_dir(&project_dir).unwrap();

        let result = handle_migrate(&config, false).await;
        crate::test_support::restore_current_dir(&original_dir);

        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(config.config_path()).await.unwrap(),
            global_original
        );
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn dry_run_does_not_convert_secure_enclave_recipients() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        let original = format!("schema_version = 2\nage_recipients = [\"{LEGACY_RECIPIENT}\"]\n");
        fs::write(config.config_path(), &original).await.unwrap();

        migrate_in_fixture(&config, true).await;

        assert_eq!(
            fs::read_to_string(config.config_path()).await.unwrap(),
            original
        );
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn dry_run_does_not_remove_or_save() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.schema_version = 0;
        fs::write(dir.join(UPDATE_CACHE_FILE), b"stale")
            .await
            .unwrap();

        migrate_in_fixture(&config, true).await;

        assert!(dir.join(UPDATE_CACHE_FILE).exists());
        assert!(!dir.join("config.toml").exists());

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn migrate_records_last_cleared_when_already_current() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);

        migrate_in_fixture(&config, false).await;

        assert_schema_recorded(config.config_path()).await;

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn migrate_current_schema_converts_legacy_project_config() {
        let _lock = crate::test_support::env_lock();
        let original_dir = std::env::current_dir().unwrap();
        let dir = make_temp_dir().await;
        let project_dir = dir.join("project");
        fs::create_dir_all(&project_dir).await.unwrap();
        let project_config = project_dir.join("shine.config.toml");
        fs::write(
            &project_config,
            format!(
                "# project key\ngpg_key_id = \"project@example.com\"\nage_recipients = [\"{LEGACY_RECIPIENT}\"]\n"
            ),
        )
        .await
        .unwrap();
        std::env::set_current_dir(&project_dir).unwrap();
        let config = Config::new_for_test(&dir);

        let result = handle_migrate(&config, false).await;
        crate::test_support::restore_current_dir(&original_dir);
        result.unwrap();

        let content = fs::read_to_string(&project_config).await.unwrap();
        assert!(!content.contains("gpg_key_id"));
        assert!(content.contains("# project key"));
        assert!(content.contains("gpg_recipients = [\"project@example.com\"]"));
        assert!(content.contains(TAGGED_RECIPIENT));

        fs::remove_dir_all(&dir).await.unwrap();
    }
}
