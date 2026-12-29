//! Personal workspace preferences and single-backend hybrid compilation caches.
//! Deliberately called only by local workspace handlers, never broker snapshots.
use super::*;
use secret::hybrid::backend_name;

const LOCAL_CONFIG: &str = "shine.config.local.toml";
const VERSION: u32 = 2;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalConfig {
    hybrid_decrypt_backend: Option<String>,
}

pub(super) async fn load_config(config: &Config, workspace: &Path) -> Result<Config> {
    Ok(load_inputs(config, workspace).await?.0)
}

pub(super) async fn load_inputs(config: &Config, workspace: &Path) -> Result<(Config, Preference)> {
    capture_preference(config.workspace_settings(workspace).await?, workspace).await
}

pub(super) async fn with_preference(effective: Config, workspace: &Path) -> Result<Config> {
    Ok(capture_preference(effective, workspace).await?.0)
}

pub(super) struct Preference {
    path: PathBuf,
    contents: Option<String>,
}

impl Preference {
    pub(super) fn verify(&self) -> Result<()> {
        let current = cache::read_text(&self.path)?;
        anyhow::ensure!(
            current.as_deref() == self.contents.as_ref(),
            "workspace decryption preference changed; retry"
        );
        Ok(())
    }
}

fn optional_text(result: std::io::Result<String>) -> std::io::Result<Option<String>> {
    match result {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) async fn capture_preference(
    mut effective: Config,
    workspace: &Path,
) -> Result<(Config, Preference)> {
    let path = workspace
        .parent()
        .context("workspace has no parent")?
        .join(LOCAL_CONFIG);
    let contents = optional_text(tokio::fs::read_to_string(&path).await)
        .with_context(|| format!("reading {}", path.display()))?;
    let Some(text) = contents.as_deref() else {
        return Ok((effective, Preference { path, contents }));
    };
    let local: LocalConfig = toml::from_str(text)
        .map_err(crate::config::config_parse_error)
        .with_context(|| format!("parsing {}", path.display()))?;
    if let Some(preference) = local.hybrid_decrypt_backend {
        let backend: BackendKind = preference.parse()?;
        if backend == BackendKind::Hybrid {
            bail!(
                "{}: hybrid_decrypt_backend must be gpg or age",
                path.display()
            );
        }
        effective.hybrid_decrypt_backend = Some(backend_name(backend).into());
    }
    Ok((effective, Preference { path, contents }))
}

#[derive(Serialize, Deserialize)]
struct Entry {
    version: u32,
    context: String,
    data: String,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    version: u32,
    context: String,
    payload: SecretPayload,
}

pub(super) fn cache_context(
    input_hash: &str,
    backend: BackendKind,
    recipients: &[String],
) -> String {
    // Length-delimited serialization binds boundaries as well as values.
    let encoded = serde_json::to_vec(&(VERSION, input_hash, backend_name(backend), recipients))
        .expect("cache context is serializable");
    format!("sha256:{}", shine_core::digest::sha256_hex(&encoded))
}

pub(super) fn validate_sources(sources: &CapturedSources) -> Result<bool> {
    // Missing layers are optional only while at least one declared source exists.
    if !sources.is_empty() && sources.iter().all(|(_, contents)| contents.is_none()) {
        bail!("none of the configured environment source files exist");
    }
    let mut has_payload = false;
    for (path, contents) in sources {
        let Some(contents) = contents else { continue };
        let source = parse_source(path, contents)?;
        has_payload |= !source.payload.data.trim().is_empty();
        super::source_payload::validate_sealed_source(
            path,
            &source,
            super::source_payload::SealHint::Include,
        )?;
        if let Some(encoded) = source.payload.data.strip_prefix(secret::hybrid::PREFIX) {
            secret::hybrid::validate(encoded)?;
        }
    }
    Ok(has_payload)
}

pub(super) async fn select(
    config: &mut Config,
    policy: &Encryption,
    sources: &CapturedSources,
) -> Result<Option<EncryptRecipients>> {
    if !validate_sources(sources)? {
        return Ok(None);
    }
    let selected = secret::hybrid::select_for_batch(config).await?;
    let recipients = clean_recipients(match selected {
        BackendKind::Gpg => &policy.gpg_recipients,
        BackendKind::Age => &policy.age_recipients,
        BackendKind::Hybrid => unreachable!(),
    });
    // Never widen a workspace's access list with global recipients.
    if recipients.is_empty() {
        return Ok(None);
    }
    Ok(Some(match selected {
        BackendKind::Gpg => EncryptRecipients::Gpg(recipients),
        BackendKind::Age => EncryptRecipients::Age(recipients),
        BackendKind::Hybrid => unreachable!(),
    }))
}

pub(super) fn matching_entry(
    contents: &str,
    context: &str,
    selected: BackendKind,
) -> Option<String> {
    let entry: Entry = toml::from_str(contents).ok()?;
    (entry.version == VERSION
        && entry.context == context
        && secret::parse_tagged_ciphertext(&entry.data).0 == selected)
        .then_some(entry.data)
}

pub(super) fn encode_entry(context: String, data: String) -> Result<String> {
    Ok(toml::to_string(&Entry {
        version: VERSION,
        context,
        data,
    })?)
}

pub(super) fn encode_payload(
    context: &str,
    values: &BTreeMap<String, String>,
) -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(toml::to_string(&Payload {
        version: VERSION,
        context: context.into(),
        payload: SecretPayload {
            version: SECRET_PAYLOAD_VERSION,
            values: values.clone().into(),
        },
    })?))
}

pub(super) fn decode_payload(plaintext: &str, context: &str) -> Result<SensitiveValues> {
    let mut payload: Payload = toml::from_str(plaintext)
        .map_err(|_| anyhow::anyhow!("invalid encrypted environment cache payload"))?;
    if payload.version != VERSION
        || payload.context != context
        || payload.payload.version != SECRET_PAYLOAD_VERSION
    {
        bail!("compiled environment cache failed integrity validation");
    }
    Ok(std::mem::take(&mut payload.payload.values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plaintext_needs_no_hybrid_backend_and_unsealed_sources_fail_early() {
        let dir = crate::test_support::make_temp_dir("shine-plain-hybrid").await;
        let mut config = Config::new_for_test(&dir);
        // Selection would fail; a secretless source must never reach selection.
        config.hybrid_decrypt_backend = Some("hybrid".into());
        let source = dir.join("source.toml");
        let captured = vec![(
            source.clone(),
            Some(Zeroizing::new("[plain]\nVALUE = 'plain'\n".into())),
        )];
        assert!(
            select(&mut config, &Encryption::default(), &captured)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            compile_captured_sources(&captured, &config).await.unwrap()["VALUE"],
            "plain"
        );
        let unsealed = vec![(
            source,
            Some(Zeroizing::new("[secret]\nTOKEN = 'pending'\n".into())),
        )];
        assert!(
            validate_sources(&unsealed)
                .unwrap_err()
                .to_string()
                .contains("not sealed")
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn local_preference_is_sparse_and_never_changes_caller_config() {
        let dir = crate::test_support::make_temp_dir("shine-local-config").await;
        let workspace = dir.join("shine.workspace.toml");
        let mut config = Config::new_for_test(&dir);
        config.hybrid_decrypt_backend = Some("gpg".into());
        let path = dir.join(LOCAL_CONFIG);
        for (contents, expected) in [
            (None, "gpg"),
            (Some("hybrid_decrypt_backend = 'age'"), "age"),
            (Some("# inherit"), "gpg"),
        ] {
            if let Some(contents) = contents {
                tokio::fs::write(&path, contents).await.unwrap();
            }
            let effective = load_config(&config, &workspace).await.unwrap();
            assert_eq!(effective.hybrid_decrypt_backend.as_deref(), Some(expected));
            assert_eq!(config.hybrid_decrypt_backend.as_deref(), Some("gpg"));
        }
        for invalid in [
            "hybrid_decrypt_backend = 'hybrid'",
            "hybrid_decrypt_backend = 'invalid'",
            "hybrid_decrypt_backend = [",
            "age_recipients = ['other']",
        ] {
            tokio::fs::write(&path, invalid).await.unwrap();
            assert!(load_config(&config, &workspace).await.is_err());
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn encrypted_context_rejects_relabelled_cache() {
        let recipients = vec!["age1test".into()];
        let context = cache_context("source-v1", BackendKind::Age, &recipients);
        assert_eq!(
            context,
            "sha256:3229e468c477b77a6a6883919fe26cfa0ddc62ada0a1d37d030aa814a98ee913"
        );
        let plaintext = toml::to_string(&Payload {
            version: VERSION,
            context: context.clone(),
            payload: SecretPayload {
                version: SECRET_PAYLOAD_VERSION,
                values: BTreeMap::from([("TOKEN".into(), "value".into())]).into(),
            },
        })
        .unwrap();
        assert_eq!(
            decode_payload(&plaintext, &context).unwrap()["TOKEN"],
            "value"
        );
        for changed in [
            cache_context("source-v2", BackendKind::Age, &recipients),
            cache_context("source-v1", BackendKind::Gpg, &recipients),
            cache_context("source-v1", BackendKind::Age, &["age1other".into()]),
        ] {
            assert!(decode_payload(&plaintext, &changed).is_err());
        }
    }

    #[test]
    fn wrong_backend_cache_is_rejected_before_tool_invocation() {
        for data in ["age:not-valid", "hybrid:not-valid"] {
            let contents = encode_entry("matching".into(), data.into()).unwrap();
            assert!(matching_entry(&contents, "matching", BackendKind::Gpg).is_none());
        }
    }
}
