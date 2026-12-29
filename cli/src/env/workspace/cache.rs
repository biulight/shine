//! Cache for workspace environments.
use super::*;
use crate::{config::ConfigInput, persist::OutputPath};
use anyhow::ensure;

pub(super) fn cache_path(workspace_path: &Path, mode: &str) -> Result<PathBuf> {
    let root = workspace_path
        .parent()
        .context("workspace path has no parent directory")?;
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let project_id = shine_core::digest::sha256_hex(canonical.as_os_str().as_encoded_bytes());
    let base = BaseDirs::new().context("resolving system cache directory")?;
    Ok(base
        .cache_dir()
        .join("shine")
        .join("projects")
        .join(project_id)
        .join(format!("env-{mode}.toml")))
}

pub(super) struct Inputs {
    pub workspace: PathBuf,
    pub workspace_arg: Option<PathBuf>,
    pub mode: String,
    pub workspace_bytes: String,
    pub sources: CapturedSources,
    // Only hybrid-derived caches depend on the personal preference file.
    pub preference: Option<local_cache::Preference>,
    pub config: Config,
}

fn context(input: &str, encryption: &EncryptRecipients, hybrid: bool) -> String {
    let backend = encryption.backend();
    let recipients = match encryption {
        EncryptRecipients::Gpg(list) | EncryptRecipients::Age(list) => list,
        EncryptRecipients::Hybrid(_) => unreachable!("cache uses one backend"),
    };
    if hybrid {
        return local_cache::cache_context(input, backend, recipients);
    }
    let bytes = serde_json::to_vec(&(
        "shine-env-cache-policy-v1",
        input,
        secret::hybrid::backend_name(backend),
        recipients,
    ))
    .expect("cache context is serializable");
    format!("sha256:{}", shine_core::digest::sha256_hex(&bytes))
}

// Rechecks run in the publication callback. A replacement FIFO must not
// block that worker, and missing sources must stay missing.
pub(super) fn read_text(path: &Path) -> Result<Option<Zeroizing<String>>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    let mut text = Zeroizing::new(String::new());
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

fn parse_cache(
    path: &Path,
    contents: &str,
    mode: &str,
    context: &str,
) -> Result<Option<CachedMode>> {
    let mut cache: CacheFile = toml::from_str(contents)
        .map_err(crate::config::config_parse_error)
        .with_context(|| format!("parsing {}", path.display()))?;
    Ok(cache.modes.remove(mode).filter(|entry| {
        !context.is_empty() && cache.version == CACHE_FORMAT_VERSION && entry.input_hash == context
    }))
}

pub(super) enum Hit {
    Ordinary(CachedMode),
    Hybrid(String),
}

impl Hit {
    pub(super) async fn decrypt(self, context: &str, config: &Config) -> Result<SensitiveValues> {
        let plaintext = Zeroizing::new(match &self {
            Self::Ordinary(entry) => secret::decrypt_with_config(&entry.data, config).await?,
            Self::Hybrid(data) => secret::decrypt_local_cache(data, config).await?,
        });
        let values = local_cache::decode_payload(&plaintext, context)?;
        if let Self::Ordinary(entry) = self {
            ensure!(
                values.keys().eq(&entry.keys),
                "compiled environment cache failed integrity validation"
            );
        }
        Ok(values)
    }
}

fn warn(action: &str, error: anyhow::Error) {
    eprintln!(
        "Warning: {action} environment cache: {}",
        crate::output::escape_controls(&format!("{error:#}"))
    );
}

impl Inputs {
    fn path(&self, backend: BackendKind) -> Result<PathBuf> {
        let path = cache_path(&self.workspace, &self.mode)?;
        Ok(if self.preference.is_some() {
            path.with_file_name(format!(
                "env-{}-hybrid-local-{}.toml",
                self.mode,
                secret::hybrid::backend_name(backend)
            ))
        } else {
            path
        })
    }

    fn verify(&self, output: &OutputPath, old: &ConfigInput, backend: BackendKind) -> Result<()> {
        let selected = find_workspace_optional(self.workspace_arg.as_deref())?
            .context("workspace disappeared")?;
        ensure!(
            selected.file_name() == self.workspace.file_name()
                && std::fs::canonicalize(selected.parent().context("workspace parent")?)?
                    == std::fs::canonicalize(self.workspace.parent().context("workspace parent")?)?
                && self.path(backend)? == output.declared()
                && read_text(&self.workspace)?.as_deref() == Some(&self.workspace_bytes),
            "workspace changed during cache update"
        );
        self.config.verify_loaded_inputs("cache update")?;
        if let Some(preference) = &self.preference {
            preference.verify()?;
        }
        for (path, contents) in &self.sources {
            ensure!(
                &read_text(path)? == contents,
                "environment source changed during cache update"
            );
        }
        output.verify()?;
        ensure!(
            &ConfigInput::capture_sync(&output.resolved)? == old,
            "cache changed during update"
        );
        Ok(())
    }

    async fn lookup(
        &self,
        path: &Path,
        context: &str,
        backend: BackendKind,
    ) -> Result<(ConfigInput, Option<Hit>)> {
        let old = ConfigInput::capture(path).await?;
        let Some(text) = old.contents.as_deref() else {
            return Ok((old, None));
        };
        let hit = if self.preference.is_some() {
            local_cache::matching_entry(text, context, backend).map(Hit::Hybrid)
        } else if let Some(entry) = parse_cache(path, text, &self.mode, context)? {
            let tag = secret::parse_tagged_ciphertext(&entry.data).0;
            // A matching ordinary record requesting age must still pass identity
            // review before a mismatched tag can fall through to source compilation.
            if tag == BackendKind::Age && tag != backend {
                self.config.decryption_identities()?;
            }
            (tag == backend).then_some(Hit::Ordinary(entry))
        } else {
            None
        };
        Ok((old, hit))
    }

    pub(super) async fn compile(
        self,
        encryption: Option<&EncryptRecipients>,
    ) -> Result<SensitiveValues> {
        let compile = || compile_captured_sources(&self.sources, &self.config);
        // Even with no recipients, retain ordinary outer-document warnings.
        // No policy means no context match, no decryption and no publication.
        let backend = encryption
            .map(EncryptRecipients::backend)
            .unwrap_or_default();
        let output = match self
            .path(backend)
            .and_then(|path| crate::persist::external_output(self.config.shine_dir(), &path))
        {
            Ok(output) => output,
            Err(error) => {
                if encryption.is_some() {
                    warn("could not update", error);
                }
                return compile().await;
            }
        };
        let input = snapshot_input_hash(
            &self.workspace,
            &self.workspace_bytes,
            &self.mode,
            &self.sources,
        );
        let context = encryption
            .map(|policy| context(&input, policy, self.preference.is_some()))
            .unwrap_or_default();
        let (old, hit) = match self.lookup(&output.resolved, &context, backend).await {
            Ok(pair) => pair,
            Err(error) if Config::is_identity_selection_error(&error) => return Err(error),
            Err(error) => {
                warn("ignoring unreadable", error);
                return compile().await;
            }
        };
        let Some(encryption) = encryption else {
            return compile().await;
        };
        if let Some(hit) = hit {
            // Cache decryption or integrity failure is terminal. No second authorization.
            return hit.decrypt(&context, &self.config).await.map_err(|error| {
                if Config::is_identity_selection_error(&error) {
                    return error;
                }
                // The captured backend diagnostic may itself contain terminal controls.
                anyhow::anyhow!(
                    "decrypting environment cache {} failed: {}\nIf this persists, move only this cache file aside and rerun the command.",
                    crate::output::escape_controls(&output.resolved.display().to_string()),
                    crate::output::escape_controls(&format!("{error:#}"))
                )
            });
        }
        let values = compile().await?;
        if let Err(error) = self
            .publish(output, old, context, &values, encryption)
            .await
        {
            warn("could not update", error);
        }
        Ok(values)
    }

    async fn publish(
        self,
        output: OutputPath,
        old: ConfigInput,
        context: String,
        values: &BTreeMap<String, String>,
        encryption: &EncryptRecipients,
    ) -> Result<()> {
        let backend = encryption.backend();
        let plaintext = local_cache::encode_payload(&context, values)?;
        self.verify(&output, &old, backend)?;
        let contents = if self.preference.is_some() {
            let data = secret::encrypt_local_cache(plaintext.as_bytes(), encryption).await?;
            local_cache::encode_entry(context, data)?
        } else {
            let data = secret::encrypt_secret(plaintext.as_bytes(), encryption).await?;
            let entry = CachedMode {
                input_hash: context,
                keys: values.keys().cloned().collect(),
                data,
            };
            toml::to_string(&CacheFile {
                version: CACHE_FORMAT_VERSION,
                project_root: self
                    .workspace
                    .parent()
                    .context("workspace parent")?
                    .to_string_lossy()
                    .into_owned(),
                modes: BTreeMap::from([(self.mode.clone(), entry)]),
            })?
        };
        output.verify()?;
        let path = output.resolved.clone();
        tokio::fs::create_dir_all(path.parent().context("cache parent")?).await?;
        crate::persist::write_checked(&path, contents, old.contents.is_some(), true, move || {
            self.verify(&output, &old, backend)
        })
        .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn malformed_cache_document_diagnostics_omit_contents_without_mutation() {
        let root = crate::test_support::make_temp_dir("shine-cache-document").await;
        let path = root.join("cache.toml");
        let read = || {
            parse_cache(
                &path,
                &std::fs::read_to_string(&path).unwrap(),
                "test",
                "snapshot",
            )
        };
        for contents in [
            "version = 'CACHE_DOCUMENT_CANARY'\nproject_root='unused'\n[modes]\n",
            "version = 1\nproject_root = 'CACHE_DOCUMENT_CANARY' unexpected\n[modes]\n",
        ] {
            tokio::fs::write(&path, contents).await.unwrap();
            let error = read().unwrap_err();
            let diagnostic = format!("{error:#}\n{error:?}");
            assert!(
                !diagnostic.contains("CACHE_DOCUMENT_CANARY"),
                "{diagnostic}"
            );
            assert!(diagnostic.contains("parsing "), "{diagnostic}");
            assert!(diagnostic.contains("cache.toml"), "{diagnostic}");
            assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), contents);
        }
        tokio::fs::write(&path, "version=1\nproject_root='unchanged'\n[modes]\n")
            .await
            .unwrap();
        assert!(read().unwrap().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn project_cache(dir: &Path, mode: &str) -> PathBuf {
        cache_path(&dir.join("shine.workspace.toml"), mode).unwrap()
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn cache_project_keys_distinguish_unrepresentable_native_paths() {
        #[cfg(unix)]
        let raw = {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(b"project-\xff".to_vec())
        };
        #[cfg(windows)]
        let raw = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0xd800])
        };
        let root = std::env::temp_dir().join(format!("shine-cache-{}", uuid::Uuid::new_v4()));
        let native = root.join(&raw);
        let alias = root.join(raw.to_string_lossy().as_ref());
        assert_ne!(native, alias);
        for mode in ["development", "production"] {
            assert_ne!(project_cache(&native, mode), project_cache(&alias, mode));
        }
    }

    #[tokio::test]
    async fn cache_project_keys_keep_utf8_and_canonical_directory_identity() {
        let root = crate::test_support::make_temp_dir("shine-cache-path").await;
        let nested = root.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let canonical = std::fs::canonicalize(&root).unwrap();
        let expected_id = shine_core::digest::sha256_hex(canonical.to_str().unwrap().as_bytes());
        let direct = project_cache(&root, "development");
        assert_eq!(direct.file_name().unwrap(), "env-development.toml");
        assert_eq!(
            direct.parent().unwrap().file_name().unwrap(),
            expected_id.as_str()
        );
        assert_eq!(direct, project_cache(&nested.join(".."), "development"));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let native = root.join(std::ffi::OsString::from_vec(b"project-\xff".to_vec()));
            if std::fs::create_dir(&native).is_ok() {
                let alias = root.join("project-\u{fffd}");
                std::fs::create_dir(&alias).unwrap();
                assert_ne!(
                    project_cache(&native, "development"),
                    project_cache(&alias, "development")
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
