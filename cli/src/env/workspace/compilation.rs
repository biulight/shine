//! Compilation for workspace environments.
use super::Digest;
use super::{
    Binding, CACHE_FORMAT_VERSION, Config, Context, Encryption, Path, PathBuf, Result,
    SensitiveValues, Sha256, Zeroize, Zeroizing, bail, effective_bindings, parse_source, secret,
    source_payload::{SealHint, decrypt_sealed_source},
};

pub(super) async fn compile_export_sources(
    sources: &[PathBuf],
    config: &Config,
    include_secrets: bool,
) -> Result<SensitiveValues> {
    let captured = capture_sources(sources).await?;
    compile_source_layers(&captured, config, include_secrets).await
}

pub(super) async fn compile_source_layers(
    sources: &CapturedSources,
    config: &Config,
    include_secrets: bool,
) -> Result<SensitiveValues> {
    let mut parsed = Vec::new();
    for (path, contents) in sources {
        if let Some(contents) = contents {
            parsed.push((path, parse_source(path, contents)?));
        }
    }
    if parsed.is_empty() {
        bail!("none of the configured environment source files exist");
    }
    if include_secrets {
        secret::review_identities(
            config,
            parsed
                .iter()
                .map(|(_, source)| source.payload.data.as_str()),
        )?;
    }
    let bindings = effective_bindings(parsed.iter().map(|(_, source)| source));
    let mut values = SensitiveValues::default();
    for (index, (path, source)) in parsed.into_iter().enumerate() {
        // Preserve validation/decryption of every source, including shadowed sources.
        if include_secrets {
            let secrets = decrypt_sealed_source(path, &source, config, SealHint::Include).await?;
            for (key, mut value) in secrets {
                if bindings.get(&key) == Some(&Binding::Secret(index)) {
                    values.insert(key, value);
                } else {
                    value.zeroize();
                }
            }
        }
        for (key, mut value) in source.plain {
            if bindings.get(&key) == Some(&Binding::Plain(index)) {
                values.insert(key, value);
            } else {
                value.zeroize();
            }
        }
    }
    Ok(values)
}

pub(super) type CapturedSources = Vec<(PathBuf, Option<Zeroizing<String>>)>;

pub(super) async fn capture_sources(sources: &[PathBuf]) -> Result<CapturedSources> {
    use tokio::io::AsyncReadExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    // Opening a FIFO must not wait for a writer before we can inspect the file type.
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let mut captured = Vec::new();
    for path in sources {
        let context = || format!("reading environment source {path:?}");
        let contents = match options.open(path).await {
            Ok(mut file) => {
                if !file.metadata().await.with_context(context)?.is_file() {
                    bail!("environment source must be a regular file: {path:?}");
                }
                let mut contents = Zeroizing::new(String::new());
                file.read_to_string(&mut contents)
                    .await
                    .with_context(context)?;
                Some(contents)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(context),
        };
        captured.push((path.clone(), contents));
    }
    Ok(captured)
}

pub(super) fn preflight_sources(
    config: &Config,
    policy: &Encryption,
    sources: &CapturedSources,
) -> Result<bool> {
    let mut age = false;
    let mut hybrid = policy
        .backend
        .as_deref()
        .is_some_and(|b| b.trim().eq_ignore_ascii_case("hybrid"));
    for (path, contents) in sources {
        if let Some(contents) = contents {
            let source = parse_source(path, contents)?;
            match secret::parse_tagged_ciphertext(&source.payload.data).0 {
                secret::BackendKind::Age => age = true,
                secret::BackendKind::Hybrid => hybrid = true,
                secret::BackendKind::Gpg => (),
            }
        }
    }
    // A matching GPG cache must not skip review of the selected age sources.
    // Hybrid compilation does its own review after validating the envelopes.
    if age && !hybrid {
        config.decryption_identities()?;
    }
    Ok(hybrid)
}

pub(super) async fn compile_captured_sources(
    sources: &CapturedSources,
    config: &Config,
) -> Result<SensitiveValues> {
    compile_source_layers(sources, config, true).await
}

pub(super) fn snapshot_input_hash(
    workspace_path: &Path,
    workspace_bytes: &str,
    mode: &str,
    sources: &CapturedSources,
) -> String {
    fn field(hash: &mut Sha256, bytes: &[u8]) {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }

    let mut hash = Sha256::new();
    hash.update(b"shine-env-input-v2\0");
    hash.update(CACHE_FORMAT_VERSION.to_le_bytes());
    field(&mut hash, mode.as_bytes());
    field(&mut hash, workspace_bytes.as_bytes());
    hash.update((sources.len() as u64).to_le_bytes());
    for (path, contents) in sources {
        field(&mut hash, path.as_os_str().as_encoded_bytes());
        hash.update([u8::from(contents.is_some())]);
        if let Some(contents) = contents {
            field(&mut hash, contents.as_bytes());
        }
    }
    field(&mut hash, workspace_path.as_os_str().as_encoded_bytes());
    format!(
        "sha256:{}",
        shine_core::digest::encode_sha256(&hash.finalize().into())
    )
}
