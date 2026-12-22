//! Sealing for workspace environments.
use super::{
    BTreeSet, BackendKind, Config, Context, DocumentMut, EncryptRecipients, Encryption, Password,
    Path, PathBuf, Result, SECRET_PAYLOAD_VERSION, SecretPayload, SecretState, SensitiveValues,
    Workspace, Zeroizing, absolute_from_current, bail, capture_sources, clean_recipients,
    decrypt_source_payload, find_workspace_optional, local_cache, parse_source, parse_workspace,
    resolve_sources, secret, value,
};
use crate::persist::OutputPath;
use std::sync::Arc;

const MISSING_RECIPIENTS: &str = "recipients are required; pass --recipient/--backend, set env.encryption in shine.workspace.toml, or set gpg_recipients/age_recipients";

pub async fn handle_seal(
    config: &Config,
    workspace_arg: Option<&Path>,
    file: Option<&Path>,
    backend_arg: Option<&str>,
    recipients_arg: &[String],
) -> Result<()> {
    let workspace_path = find_workspace_optional(workspace_arg)?;
    let lock_scope = workspace_path
        .as_deref()
        .or(file)
        .context("workspace or source file required")?;
    let state = config.shine_dir();
    let lock_path = lock_scope
        .parent()
        .context("seal lock scope has no parent directory")?
        .join(".shine-seal.lock");
    let lock_target = OutputPath::new(state, &lock_path)?;
    // This first read only selects potential writes. Capture the authoritative policy
    // and sources under the lock, including any changes before acquisition.
    let preliminary = if let Some(file) = file {
        vec![absolute_from_current(file)?]
    } else {
        let text = tokio::fs::read_to_string(lock_scope).await?;
        workspace_sources(lock_scope, &parse_workspace(lock_scope, &text)?)?
    };
    let check_temp =
        || crate::persist::check_output_directory(state, &std::env::temp_dir(), std::iter::empty());
    let temp = check_temp();
    for path in &preliminary {
        let exists = path.try_exists()?;
        if file.is_some() || exists {
            OutputPath::seal_source(state, &config.home_dir, path)?;
        }
        if temp.is_err() && exists {
            validate_seal_source(path)?;
        }
    }
    // Only old payloads need a private decryption file. If temp is unavailable,
    // determine whether it is a destination before creating the persistent lock.
    if let Err(error) = temp {
        for (path, contents) in capture_sources(&preliminary).await? {
            if let Some(contents) = contents
                && parse_source(&path, &contents)?.has_payload()
            {
                return Err(error);
            }
        }
    }
    let lock = acquire_seal_lock(lock_scope, &lock_target)?;
    lock_target.verify()?;
    let local_config = config
        .workspace_settings(&absolute_from_current(lock_scope)?)
        .await?;
    let (local_config, preference) = match &workspace_path {
        Some(path) => {
            let (config, preference) = local_cache::capture_preference(local_config, path).await?;
            (config, Some(preference))
        }
        None => (local_config, None),
    };
    let config = Arc::new(local_config);
    let workspace_snapshot = match &workspace_path {
        Some(path) => Some(tokio::fs::read_to_string(path).await?),
        None => None,
    };
    let workspace = workspace_path
        .as_ref()
        .zip(workspace_snapshot.as_ref())
        .map(|(path, text)| parse_workspace(path, text))
        .transpose()?;
    let mut encryption = resolve_seal_encryption(
        backend_arg,
        recipients_arg,
        workspace
            .as_ref()
            .map(|workspace| &workspace.env.encryption),
        &config,
    )?;

    let candidates = if let Some(file) = file {
        vec![absolute_from_current(file)?]
    } else {
        let workspace_path = workspace_path
            .as_deref()
            .context("shine.workspace.toml was not found; pass FILE or --workspace")?;
        let workspace = workspace.as_ref().expect("workspace path has workspace");
        workspace_sources(workspace_path, workspace)?
    };

    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    let mut targets = Vec::new();
    for path in candidates {
        if let Err(error) = validate_seal_source(&path) {
            if file.is_none()
                && error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            return Err(error);
        }
        if same_file::Handle::from_path(&path)? == lock {
            bail!(
                "environment source {} is the active seal lock; rename the source before sealing",
                crate::output::escape_controls(&path.display().to_string())
            );
        }
        if seen.insert(std::fs::canonicalize(&path)?) {
            let target = OutputPath::seal_source(state, &config.home_dir, &path)?;
            // A different directory may contain a legitimate same-named source.
            // Pin it before any file is edited and exclude concurrent seal owners.
            let source_lock = if shine_core::runtime::is_configuration_sidecar(&target.resolved) {
                let file = super::file_groups::platform::open_read(&target.resolved)?;
                file.try_lock_shared().context(
                    "environment source may be an active seal lock; check the selected sources",
                )?;
                Some(same_file::Handle::from_file(file)?)
            } else {
                None
            };
            targets.push((target, source_lock));
            files.push(path);
        }
    }
    if files.is_empty() {
        bail!("no workspace environment source files were found");
    }
    let captured = capture_sources(&files).await?;
    let mut contains_secrets = false;
    let mut needs_decryption = false;
    let mut uses_preference = false;
    for (path, contents) in &captured {
        let source = parse_source(
            path,
            contents
                .as_deref()
                .context("source disappeared before sealing")?,
        )?;
        contains_secrets |= !source.secret.is_empty();
        needs_decryption |= source.has_payload();
        secret::review_identities(&config, std::iter::once(source.payload.data.as_str()))?;
        if let (BackendKind::Hybrid, encoded) =
            secret::parse_tagged_ciphertext(&source.payload.data)
        {
            uses_preference = true;
            secret::hybrid::validate(encoded).with_context(|| {
                format!(
                    "checking hybrid payload in {}",
                    crate::output::escape_controls(&path.display().to_string())
                )
            })?;
        }
    }
    if needs_decryption {
        check_temp()?;
    }
    if contains_secrets {
        encryption.as_ref().context(MISSING_RECIPIENTS)?;
    }
    if let Some(EncryptRecipients::Hybrid(recipients)) = &mut encryption {
        recipients.prepare().await?;
    } else if workspace
        .as_ref()
        .and_then(|w| w.env.encryption.backend.as_deref())
        == Some("hybrid")
    {
        eprintln!("This seal explicitly targets only the selected single-backend recipient group.");
    }
    if contains_secrets && let Some(EncryptRecipients::Age(recipients)) = &encryption {
        secret::preflight_age_recipients(recipients).await?;
    }
    // Keep the held lock alive through the blocking publication task, including
    // its second check after the private staging file has been synced.
    let discover = workspace_arg.is_none();
    let selected = workspace_path.clone();
    let inputs = Arc::clone(&config);
    let verify = Arc::new(move || -> Result<()> {
        if discover {
            anyhow::ensure!(
                find_workspace_optional(None)? == selected,
                "workspace selection changed during sealing; retry"
            );
        }
        inputs.verify_loaded_inputs("sealing")?;
        if let Some(preference) = preference.as_ref().filter(|_| uses_preference) {
            preference.verify()?;
        }
        lock_target.verify()?;
        crate::persist::check_lock_file(&lock_target.resolved, "seal")?;
        anyhow::ensure!(
            same_file::Handle::from_path(&lock_target.resolved)? == lock,
            "seal lock changed; source not updated; retry"
        );
        Ok(())
    });
    for (completed, ((path, contents), (target, source_lock))) in
        captured.iter().zip(targets).enumerate()
    {
        let result = async {
            verify()?;
            target.verify()?;
            if let Some((path, original)) =
                workspace_path.as_deref().zip(workspace_snapshot.as_deref())
            {
                verify_snapshot(path, original)?;
            }
            let contents = contents
                .as_deref()
                .context("source disappeared before sealing")?;
            let updated = prepare_sealed_file(path, contents, &config, encryption.as_ref()).await?;
            let verify = Arc::clone(&verify);
            let source_path = source_lock.map(|held| (target.resolved.clone(), held));
            replace_sealed_file(
                target,
                updated.as_bytes(),
                contents,
                workspace_path.as_deref().zip(workspace_snapshot.as_deref()),
                move || {
                    verify()?;
                    if let Some((path, held)) = &source_path {
                        anyhow::ensure!(
                            same_file::Handle::from_path(path)? == *held,
                            "seal source lock changed; retry"
                        );
                    }
                    Ok(())
                },
            )
            .await
        }
        .await;
        result.with_context(|| format!("sealing stopped: {completed} completed, current file {} not confirmed, {} unprocessed; check the current file before retrying", crate::output::escape_controls(&path.display().to_string()), captured.len() - completed - 1))?;
        println!(
            "sealed {}",
            crate::output::escape_controls(&path.display().to_string())
        );
    }
    Ok(())
}

/// Resolve the backend + recipients to encrypt with for `seal`/`run`, in
/// CLI > workspace `env.encryption` > owning project > user precedence. Returns `None` when
/// nothing is configured anywhere, so sealing secretless files never
/// requires a recipient.
pub(super) fn resolve_seal_encryption(
    cli_backend: Option<&str>,
    cli_recipients: &[String],
    workspace_encryption: Option<&Encryption>,
    config: &Config,
) -> Result<Option<EncryptRecipients>> {
    let backend = resolve_backend(
        cli_backend,
        workspace_encryption.and_then(|encryption| encryption.backend.as_deref()),
        config.secret_backend.as_deref(),
    )?;

    if backend == BackendKind::Hybrid {
        if !cli_recipients.is_empty() {
            bail!("hybrid rejects --recipient; edit both workspace recipient lists");
        }
        let workspace = workspace_encryption.context("hybrid requires workspace access lists")?;
        return Ok(Some(EncryptRecipients::Hybrid(
            secret::hybrid::Recipients::new(
                clean_recipients(&workspace.gpg_recipients),
                clean_recipients(&workspace.age_recipients),
            )?,
        )));
    }
    let cli_recipients = clean_recipients(cli_recipients);
    if !cli_recipients.is_empty() {
        return Ok(Some(match backend {
            BackendKind::Gpg => EncryptRecipients::Gpg(cli_recipients),
            BackendKind::Age => EncryptRecipients::Age(cli_recipients),
            BackendKind::Hybrid => unreachable!(),
        }));
    }

    match backend {
        BackendKind::Hybrid => unreachable!(),
        BackendKind::Gpg => {
            let workspace_recipients = workspace_encryption
                .map(|encryption| clean_recipients(&encryption.gpg_recipients))
                .unwrap_or_default();
            let recipients = if !workspace_recipients.is_empty() {
                workspace_recipients
            } else {
                clean_recipients(&config.gpg_recipients)
            };
            Ok((!recipients.is_empty()).then_some(EncryptRecipients::Gpg(recipients)))
        }
        BackendKind::Age => {
            let workspace_recipients = workspace_encryption
                .map(|encryption| clean_recipients(&encryption.age_recipients))
                .unwrap_or_default();
            let recipients = if !workspace_recipients.is_empty() {
                workspace_recipients
            } else {
                clean_recipients(&config.age_recipients)
            };
            Ok((!recipients.is_empty()).then_some(EncryptRecipients::Age(recipients)))
        }
    }
}

pub(super) fn resolve_backend(
    cli_backend: Option<&str>,
    workspace_backend: Option<&str>,
    config_backend: Option<&str>,
) -> Result<BackendKind> {
    if config_backend.is_some_and(|value| value.trim().eq_ignore_ascii_case("hybrid")) {
        bail!("global secret_backend cannot be hybrid; use workspace access lists");
    }
    for candidate in [cli_backend, workspace_backend, config_backend] {
        if let Some(value) = candidate.map(str::trim).filter(|value| !value.is_empty()) {
            return value.parse();
        }
    }
    Ok(BackendKind::default())
}

fn workspace_sources(path: &Path, workspace: &Workspace) -> Result<Vec<PathBuf>> {
    let mut modes = workspace.env.modes.clone();
    if let Some(default_mode) = &workspace.env.default_mode
        && !modes.contains(default_mode)
    {
        modes.push(default_mode.clone());
    }
    if modes.is_empty()
        && workspace
            .env
            .files
            .iter()
            .any(|file| file.contains("{mode}"))
    {
        bail!("env.modes or env.default_mode is required to seal mode-specific files");
    }
    if modes.is_empty() {
        modes.push(String::new());
    }

    let mut unique = BTreeSet::new();
    for mode in modes {
        unique.extend(resolve_sources(path, &workspace.env.files, &mode)?);
    }
    Ok(unique.into_iter().collect())
}

pub(super) async fn prepare_sealed_file(
    path: &Path,
    contents: &str,
    config: &Config,
    encryption: Option<&EncryptRecipients>,
) -> Result<String> {
    let source = parse_source(path, contents)?;
    let mut old_values = SecretPayload {
        version: SECRET_PAYLOAD_VERSION,
        values: decrypt_source_payload(path, &source, config).await?,
    };
    let mut new_values = SecretPayload {
        version: SECRET_PAYLOAD_VERSION,
        values: SensitiveValues::default(),
    };

    for (key, state) in &source.secret {
        crate::env::validate_env_key(key)?;
        let secret = match state {
            SecretState::Sealed(true) => old_values
                .values
                .remove(key)
                .with_context(|| format!("{key} is marked sealed but is missing from payload"))?,
            SecretState::Sealed(false) => Password::new()
                .with_prompt(format!("Enter {key}"))
                .with_confirmation("Confirm value", "Values did not match")
                .interact()
                .with_context(|| format!("reading {key}"))?,
            SecretState::Plain(value) => value.clone(),
        };
        new_values.values.insert(key.clone(), secret);
    }

    let encoded = if new_values.values.is_empty() {
        String::new()
    } else {
        let encryption = encryption.context(MISSING_RECIPIENTS)?;
        let plaintext = Zeroizing::new(toml::to_string(&new_values)?);
        secret::encrypt_secret(plaintext.as_bytes(), encryption).await?
    };

    let mut document = contents
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("invalid source syntax for update"))?;
    for key in source.secret.keys() {
        let item = &mut document["secret"][key];
        let decor = item.as_value().map(|value| value.decor().clone());
        *item = value(true);
        if let (Some(decor), Some(value)) = (decor, item.as_value_mut()) {
            *value.decor_mut() = decor;
        }
    }
    if !document.contains_key("payload") {
        document["payload"] = toml_edit::table();
    }
    document["payload"]["data"] = value(encoded);
    Ok(document.to_string())
}

fn acquire_seal_lock(scope: &Path, target: &OutputPath) -> Result<same_file::Handle> {
    // A missing explicit FILE must not be created by opening the lock at the same path.
    scope.metadata().context("resolving seal lock scope")?;
    target.verify()?;
    let path = &target.resolved;
    crate::persist::check_lock_file(path, "seal")?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).context("opening seal lock")?;
    file.try_lock()
        .context("another Shine seal is active; retry when it finishes")?;
    // The identity handle owns the locked file until sealing returns.
    Ok(same_file::Handle::from_file(file)?)
}

fn validate_seal_source(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("inspecting environment source {}", path.display()))?;
    if !metadata.is_file() {
        bail!(
            "sealing requires a regular environment source file, not a symbolic link: {}",
            path.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            bail!(
                "sealing requires an environment source file with one hard link: {}",
                path.display()
            );
        }
    }
    Ok(())
}

fn verify_snapshot(path: &Path, original: &str) -> Result<()> {
    let current = Zeroizing::new(
        std::fs::read(path).context("cannot recheck seal snapshot; source not updated")?,
    );
    if current.as_slice() != original.as_bytes() {
        bail!("seal snapshot changed; source not updated; retry");
    }
    Ok(())
}

pub(super) async fn replace_sealed_file(
    target: OutputPath,
    contents: &[u8],
    original: &str,
    workspace: Option<(&Path, &str)>,
    verify: impl Fn() -> Result<()> + Send + 'static,
) -> Result<()> {
    let workspace =
        workspace.map(|(path, bytes)| (path.to_owned(), Zeroizing::new(bytes.to_owned())));
    let original = Zeroizing::new(original.to_owned());
    let path = target.resolved.clone();
    let bytes = Zeroizing::new(contents.to_vec());
    let recheck = move || {
        verify()?;
        target.verify()?;
        if let Some((path, original)) = &workspace {
            verify_snapshot(path, original)?;
        }
        validate_seal_source(&target.resolved)?;
        verify_snapshot(&target.resolved, &original)
    };
    #[cfg(windows)]
    if shine_core::runtime::is_configuration_sidecar(&path) {
        return crate::persist::replace_locked_seal_source(&path, bytes, recheck)
            .await
            .context("replacing sealed source");
    }
    crate::persist::write_checked(&path, bytes, true, true, recheck)
        .await
        .context("replacing sealed source")
}
