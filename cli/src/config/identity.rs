//! Select only user identities. A historical project may require review but
//! can never contribute an identity path to a backend.
use super::Config;
use crate::output::escape_controls;
use anyhow::{Context, Result, ensure};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

pub(super) type Review = Arc<OnceLock<Result<Vec<PathBuf>, String>>>;

// Unlike unreadable cache data, selection failures must stop the invocation.
#[derive(Debug)]
struct IdentitySelectionError(String);

impl std::fmt::Display for IdentitySelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for IdentitySelectionError {}

impl Config {
    fn configured_identities<'a>(
        &self,
        values: impl Iterator<Item = &'a str>,
    ) -> (Vec<PathBuf>, bool) {
        let mut paths = Vec::new();
        let mut relative = false;
        for value in values.map(str::trim).filter(|s| !s.is_empty()) {
            let path = Path::new(value);
            let path = match path.strip_prefix("~") {
                Ok(rest) => self.home_dir.join(rest),
                Err(_) => path.to_owned(),
            };
            relative |= !path.is_absolute();
            // A drive-relative Windows operand must never select that drive's cwd.
            let path = if path.has_root()
                || matches!(
                    path.components().next(),
                    Some(std::path::Component::Prefix(_))
                ) {
                path
            } else {
                self.shine_dir().join(path)
            };
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        (paths, relative)
    }

    fn user_identities(&self) -> (Vec<PathBuf>, bool) {
        self.configured_identities(
            self.age_identity
                .iter()
                .chain(&self.age_identities)
                .map(String::as_str),
        )
    }

    pub(crate) fn has_explicit_age_identities(&self) -> bool {
        !self.user_identities().0.is_empty()
    }

    /// Only a nonempty, fully specified historical set can be compared without
    /// probing a project path or relying on the presence of a fallback file.
    pub(super) fn project_identity_needs_review(&self, table: &toml::Table) -> bool {
        if !table.contains_key("age_identity") && !table.contains_key("age_identities") {
            return false;
        }
        let primary = table.get("age_identity").map(toml::Value::as_str);
        let additional = table.get("age_identities").map(toml::Value::as_array);
        if matches!(primary, Some(None)) || matches!(additional, Some(None)) {
            return true;
        }
        let additional = additional.flatten().map_or(&[][..], Vec::as_slice);
        if !additional.iter().all(toml::Value::is_str) {
            return true;
        }
        let (old, relative) = self.configured_identities(
            primary
                .flatten()
                .into_iter()
                .chain(additional.iter().filter_map(toml::Value::as_str)),
        );
        relative || old.is_empty() || old != self.user_identities().0
    }

    /// For metadata and registration only. Readers must call decryption_identities.
    pub fn resolved_age_identities(&self) -> Vec<PathBuf> {
        let (mut paths, _) = self.user_identities();
        if paths.is_empty() {
            let default = self.shine_dir().join("age/identity.txt");
            if default.is_file() {
                paths.push(default);
            }
        }
        paths
    }

    pub(crate) fn identity_review_required(&self) -> bool {
        self.legacy_project.identity || self.user_identities().1
    }

    pub(crate) fn is_identity_selection_error(error: &anyhow::Error) -> bool {
        error.is::<IdentitySelectionError>()
    }

    pub(crate) fn decryption_identities(&self) -> Result<Vec<PathBuf>> {
        self.checked_identities()
            .map_err(|error| IdentitySelectionError(error.to_string()).into())
    }

    fn checked_identities(&self) -> Result<Vec<PathBuf>> {
        let paths = self.resolved_age_identities();
        ensure!(
            paths.iter().all(|path| path.is_absolute()),
            "cannot resolve age identity relative to the runtime; set an absolute user path"
        );
        let caller = if self.identity_review.get().is_none() {
            self.workspace_caller_input()?
        } else {
            None
        };
        let caller_legacy = if let Some(input) = &caller
            && !self.config_inputs.contains(input)
        {
            let text = input
                .contents
                .as_deref()
                .context("project config disappeared; retry")?;
            let table = toml::from_str(text)
                .map_err(super::config_parse_error)
                .context("checking historical identities in the calling project")?;
            self.project_identity_needs_review(&table)
        } else {
            false
        };
        if caller_legacy || self.identity_review_required() || self.identity_review.get().is_some()
        {
            let approved = self
                .identity_review
                .get_or_init(|| {
                    self.review_identities(&paths, caller_legacy, caller.as_ref())
                        .map(|()| paths.clone())
                        .map_err(|e| e.to_string())
                })
                .as_ref()
                .map_err(|message| anyhow::anyhow!("{message}"))?;
            ensure!(
                approved == &paths,
                "user age identities changed after confirmation; retry"
            );
        }
        Ok(paths)
    }

    fn review_identities(
        &self,
        paths: &[PathBuf],
        caller_legacy: bool,
        caller: Option<&super::ConfigInput>,
    ) -> Result<()> {
        let reason = if caller_legacy || self.legacy_project.identity {
            "legacy project identity settings have been ignored"
        } else {
            "relative age identity paths now use the user configuration directory"
        };
        let stdin = std::io::stdin();
        let mut stderr = std::io::stderr().lock();
        ensure!(
            stdin.is_terminal() && stderr.is_terminal(),
            "{reason}; confirmation requires a terminal. Set absolute user paths in config.toml and remove obsolete project identity settings"
        );
        writeln!(stderr, "Identity review required because {reason}.")?;
        writeln!(stderr, "User age identities in order:")?;
        if paths.is_empty() {
            writeln!(stderr, "  (none)")?;
        }
        for path in paths {
            let text = path
                .to_str()
                .context("cannot display a non-UTF-8 identity path for confirmation")?;
            writeln!(stderr, "  {}", escape_controls(text))?;
        }
        write!(stderr, "Use these identities for this invocation? [y/N] ")?;
        stderr.flush()?;
        drop(stderr);
        let mut answer = String::new();
        stdin.read_line(&mut answer)?;
        ensure!(
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            "age identity confirmation cancelled"
        );
        self.verify_loaded_inputs("identity confirmation")?;
        ensure!(
            self.workspace_caller_input()?.as_ref() == caller,
            "calling project changed during identity confirmation; retry"
        );
        ensure!(
            paths == self.resolved_age_identities(),
            "user age identities changed during confirmation; retry"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Config {
        pub(crate) fn record_identity_review_for_test(&self) {
            assert!(self.identity_review_required());
            self.identity_review
                .set(Ok(self.resolved_age_identities()))
                .unwrap();
        }
    }

    #[tokio::test]
    async fn f14_resolves_from_runtime_and_falls_back_only_for_an_empty_set() {
        let root = crate::test_support::make_temp_dir("shine-f14").await;
        let mut config = Config::new_for_test(&root);
        config.home_dir = root.join("home");
        let default = root.join("age/identity.txt");
        std::fs::create_dir_all(default.parent().unwrap()).unwrap();
        std::fs::write(&default, "synthetic").unwrap();
        config.age_identities = vec![" ".into()];
        assert_eq!(config.decryption_identities().unwrap(), [default]);
        config.age_identity = Some("missing".into());
        config.age_identities = vec!["~/other".into(), "missing".into()];
        assert_eq!(
            config.resolved_age_identities(),
            [root.join("missing"), root.join("home/other")]
        );
        assert!(config.identity_review_required());
        config.age_identity = Some(root.join("explicit-missing").to_str().unwrap().into());
        config.age_identities.clear();
        assert_eq!(
            config.decryption_identities().unwrap(),
            [root.join("explicit-missing")]
        );
        let path = toml::Value::try_from(root.join("explicit-missing")).unwrap();
        for (declaration, review) in [
            (format!("age_identity={path}"), false),
            (format!("age_identities=[{path},{path}]"), false),
            (format!("age_identities=[{path},42]"), true),
            ("age_identity='explicit-missing'".to_owned(), true),
            ("age_identities=[]".to_owned(), true),
        ] {
            assert_eq!(
                config.project_identity_needs_review(&toml::from_str(&declaration).unwrap()),
                review,
                "{declaration}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stage36_changed_selection_is_fatal_even_after_successful_review() {
        let mut config = Config::new_for_test(&std::env::temp_dir());
        config.age_identity = Some("relative".into());
        config.record_identity_review_for_test();
        assert_eq!(
            config.decryption_identities().unwrap(),
            [config.shine_dir().join("relative")]
        );
        config.age_identity = Some("different".into());
        let error = config.decryption_identities().unwrap_err().context("cache");
        assert!(Config::is_identity_selection_error(&error));
    }

    #[cfg(windows)]
    #[test]
    fn f14_drive_relative_and_rooted_paths_cannot_use_a_drive_working_directory() {
        let mut config = Config::new_for_test(Path::new(r"C:\state"));
        for input in [r"D:secret", r"\secret"] {
            config.age_identity = Some(input.into());
            assert!(config.decryption_identities().is_err());
        }
    }
}
