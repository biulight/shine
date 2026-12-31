//! Explicit, snapshot-bound binary secret files. No plaintext cache or implicit release.
pub(crate) mod filesystem;
pub(crate) mod platform;

use super::*;
use crate::commands::{EnvRunCommand, EnvSealCommand, EnvWorkspaceExportCommand};
use crate::output::escape_controls;
use anyhow::ensure;
use filesystem::{CapturedFile, Materialized, PathLocks, check_git, check_path};
use std::fs;

pub(super) const MAX_FILE: usize = 16 * 1024 * 1024;
const MAX_TOTAL: usize = 64 * 1024 * 1024;
pub(super) const MAX_CIPHER: usize = 32 * 1024 * 1024;
const MAX_CIPHER_TOTAL: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileGroup {
    pub files: Vec<Mapping>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mapping {
    source: String,
    target: String,
}

#[derive(Clone, Copy)]
enum FileGroupOperation {
    Seal,
    Run,
    Export,
}

impl FileGroupOperation {
    fn input<'a>(self, source: &'a Path, target: &'a Path) -> (&'a Path, usize) {
        match self {
            Self::Seal => (target, MAX_FILE),
            Self::Run | Self::Export => (source, MAX_CIPHER),
        }
    }
    fn verb(self) -> &'static str {
        match self {
            Self::Seal => "seal",
            Self::Run => "decrypt temporarily",
            Self::Export => "export plaintext",
        }
    }
}

#[derive(Clone, Copy)]
enum PreviewOutput {
    Stdout,
    Stderr,
}
impl PreviewOutput {
    fn emit(self, line: String) {
        match self {
            Self::Stdout => println!("{line}"),
            Self::Stderr => eprintln!("{line}"),
        }
    }
}

struct Selection {
    workspace_path: PathBuf,
    workspace_bytes: String,
    workspace: Workspace,
    root: PathBuf,
    mode: String,
    mappings: Vec<(PathBuf, PathBuf)>,
}

impl Selection {
    fn lock_outputs(
        &self,
        state: &Path,
        operation: FileGroupOperation,
        remove_plaintext: bool,
    ) -> Result<PathLocks> {
        let mut outputs = Vec::new();
        for (source, target) in &self.mappings {
            if matches!(operation, FileGroupOperation::Seal) {
                outputs.push(crate::persist::external_output(state, source)?);
            }
            if !matches!(operation, FileGroupOperation::Seal) || remove_plaintext {
                outputs.push(crate::persist::external_output(state, target)?);
            }
        }
        let locks = PathLocks::acquire(state, &self.root, &self.workspace_path, &self.mappings)?;
        for output in outputs {
            output.verify()?;
        }
        Ok(locks)
    }

    fn resolve_workspace(workspace: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
        let path = find_workspace_optional(workspace)?.context("workspace required")?;
        // Canonicalize only the workspace parent, so linked workspace files remain visible.
        let root = fs::canonicalize(path.parent().context("workspace parent required")?)?;
        let workspace_path = root.join(path.file_name().context("workspace filename required")?);
        Ok((root, workspace_path))
    }

    async fn load(workspace: Option<&Path>, mode: Option<&str>, groups: &[String]) -> Result<Self> {
        let (root, workspace_path) = Self::resolve_workspace(workspace)?;
        check_path(&root, &workspace_path)?;
        let workspace_bytes = fs::read_to_string(&workspace_path)?;
        let workspace = parse_workspace(&workspace_path, &workspace_bytes)?;
        ensure!(
            workspace.version == 3,
            "file groups require workspace version 3"
        );
        let mode = mode
            .or(workspace.env.default_mode.as_deref())
            .context("pass --mode or set env.default_mode")?
            .to_owned();
        validate_mode(&mode)?;
        ensure!(
            workspace.env.modes.contains(&mode)
                || workspace.env.default_mode.as_ref() == Some(&mode),
            "undeclared file-group mode {mode}"
        );
        let mut mappings = Vec::new();
        let mut seen = BTreeSet::new();
        for name in groups {
            if !seen.insert(name) {
                continue;
            }
            let group = workspace
                .file_groups
                .get(name)
                .with_context(|| format!("unknown file group {name}"))?;
            for mapping in &group.files {
                let source = filesystem::resolve(&root, &mapping.source, &mode)?;
                let target = filesystem::resolve(&root, &mapping.target, &mode)?;
                mappings.push((source, target));
            }
        }
        let workspace_key = PathBuf::from(
            String::from_utf8_lossy(&platform::path_key(&workspace_path)).into_owned(),
        );
        let paths = mappings
            .iter()
            .flat_map(|(s, t)| [s, t])
            .map(|path| {
                PathBuf::from(String::from_utf8_lossy(&platform::path_key(path)).into_owned())
            })
            .collect::<Vec<_>>();
        for (i, a) in paths.iter().enumerate() {
            ensure!(
                !a.starts_with(&workspace_key) && !workspace_key.starts_with(a),
                "mapping overlaps workspace file"
            );
            for b in &paths[i + 1..] {
                ensure!(
                    !a.starts_with(b) && !b.starts_with(a),
                    "file-group mappings overlap: {} and {}",
                    a.display(),
                    b.display()
                );
            }
        }
        Ok(Self {
            workspace_path,
            workspace_bytes,
            workspace,
            root,
            mode,
            mappings,
        })
    }

    fn verify(&self) -> Result<()> {
        self.verify_workspace()?;
        self.verify_mappings()
    }

    fn verify_workspace(&self) -> Result<()> {
        check_path(&self.root, &self.workspace_path)?;
        ensure!(
            fs::read_to_string(&self.workspace_path)? == self.workspace_bytes,
            "workspace changed during file-group operation"
        );
        Ok(())
    }

    fn verify_mappings(&self) -> Result<()> {
        for (source, target) in &self.mappings {
            check_path(&self.root, source)?;
            check_path(&self.root, target)?;
            check_git(&self.root, target)?;
        }
        Ok(())
    }

    fn preflight(&self, operation: FileGroupOperation) -> Result<()> {
        self.verify()?;
        for (source, target) in &self.mappings {
            let (required, limit) = operation.input(source, target);
            ensure!(
                required.is_file(),
                "required file missing: {}",
                required.display()
            );
            ensure!(
                fs::metadata(required)?.len() <= limit as u64,
                "file exceeds size limit: {}",
                required.display()
            );
            if matches!(
                operation,
                FileGroupOperation::Run | FileGroupOperation::Export
            ) {
                ensure!(
                    !target.try_exists()?,
                    "plaintext target already exists; inspect it before retrying: {}",
                    target.display()
                );
            }
        }
        Ok(())
    }

    fn preview(&self, operation: FileGroupOperation, output: PreviewOutput) {
        output.emit(format!(
            "File groups for mode {} (metadata only)",
            self.mode
        ));
        for (source, target) in &self.mappings {
            let (from, to) = match operation {
                FileGroupOperation::Seal => (target, source),
                FileGroupOperation::Run | FileGroupOperation::Export => (source, target),
            };
            output.emit(format!(
                "Would {} {:?} -> {:?}",
                operation.verb(),
                from.to_string_lossy(),
                to.to_string_lossy()
            ));
        }
    }
}

/// Seal target plaintext into source ciphertext; ordinary env sealing stays separate.
pub async fn handle_seal(config: &Config, command: &EnvSealCommand) -> Result<()> {
    platform::prepare(seal_inner(config, command)).await
}

async fn seal_inner(config: &Config, command: &EnvSealCommand) -> Result<()> {
    let selected = Selection::load(
        command.workspace.as_deref(),
        command.mode.as_deref(),
        &command.file_groups,
    )
    .await?;
    selected.preview(FileGroupOperation::Seal, PreviewOutput::Stdout);
    selected.preflight(FileGroupOperation::Seal)?;
    if command.dry_run {
        return Ok(());
    }
    let locks = selected.lock_outputs(
        config.shine_dir(),
        FileGroupOperation::Seal,
        command.remove_plaintext,
    )?;
    selected.preflight(FileGroupOperation::Seal)?;
    let effective = config.workspace_settings(&selected.workspace_path).await?;
    let (mut config, preference) =
        local_cache::capture_preference(effective, &selected.workspace_path).await?;
    let mut recipients = resolve_seal_encryption(
        command.backend.as_deref(),
        &command.recipients,
        Some(&selected.workspace.env.encryption),
        &config,
    )?
    .context("file sealing requires encryption recipients")?;
    let uses_preference = command.remove_plaintext && recipients.backend() == BackendKind::Hybrid;
    let verify_policy = |config: &Config| -> Result<()> {
        ensure!(
            Selection::resolve_workspace(command.workspace.as_deref())?.1
                == selected.workspace_path,
            "workspace selection changed during file-group sealing; retry"
        );
        // Git inspection may have blocked since the previous workspace read.
        selected.verify_workspace()?;
        config.verify_loaded_inputs("file-group sealing")?;
        if uses_preference {
            preference.verify()?;
        }
        locks.verify()
    };
    let mut plain = Vec::new();
    let mut previous = Vec::new();
    let mut cipher_total = 0;
    let mut total = 0;
    for (source, target) in &selected.mappings {
        let file = CapturedFile::read(&selected.root, target, MAX_FILE.min(MAX_TOTAL - total))?;
        total += file.bytes.len();
        ensure!(total <= MAX_TOTAL, "selected plaintext exceeds 64 MiB");
        plain.push(file);
        let old = CapturedFile::optional(
            &selected.root,
            source,
            MAX_CIPHER.min(MAX_CIPHER_TOTAL - cipher_total),
        )?;
        if let Some(old) = &old {
            cipher_total += old.bytes.len();
            validate_cipher(&old.bytes)?;
        }
        previous.push(old);
    }
    // Removing plaintext requires a local round trip after encryption.
    if command.remove_plaintext && recipients.backend() != BackendKind::Gpg {
        config.decryption_identities()?;
    }
    match &mut recipients {
        EncryptRecipients::Hybrid(recipients) => recipients.prepare().await?,
        EncryptRecipients::Age(recipients) => secret::preflight_age_recipients(recipients).await?,
        EncryptRecipients::Gpg(_) => (),
    }
    let mut encrypted = Vec::new();
    let mut encrypted_total = 0;
    for file in &plain {
        let value = secret::encrypt_bytes(&file.bytes, &recipients)
            .await
            .map_err(|_| anyhow::anyhow!("file encryption failed or was cancelled"))?;
        ensure!(value.len() <= MAX_CIPHER, "ciphertext exceeds size limit");
        encrypted_total += value.len();
        ensure!(
            encrypted_total <= MAX_CIPHER_TOTAL,
            "selected ciphertext exceeds 128 MiB"
        );
        validate_cipher(value.as_bytes())?;
        encrypted.push(value);
    }
    selected.verify_mappings()?;
    verify_policy(&config)?;
    for file in &plain {
        file.verify(&selected.root)?;
    }
    for (index, (source, _)) in selected.mappings.iter().enumerate() {
        // Give prepare a cancellation point between synchronous publications.
        if index != 0 {
            tokio::task::yield_now().await;
        }
        let result = filesystem::write_cipher(
            config.shine_dir(),
            &selected.root,
            source,
            encrypted[index].as_bytes(),
            previous[index].take(),
            || {
                selected.verify_mappings()?;
                plain[index].verify(&selected.root)?;
                verify_policy(&config)
            },
        );
        result.with_context(|| format!("sealing stopped: {index} completed; {} and later files not confirmed; plaintext retained", escape_controls(&source.display().to_string())))?;
        println!("Sealed {}", escape_controls(&source.display().to_string()));
    }
    if command.remove_plaintext {
        if encrypted.iter().any(|value| value.starts_with("hybrid:"))
            && config.hybrid_decrypt_backend.is_none()
        {
            secret::hybrid::select_for_batch(&mut config).await?;
        }
        let mut written = Vec::new();
        for (((source, _), expected), ciphertext) in
            selected.mappings.iter().zip(&plain).zip(&encrypted)
        {
            verify_policy(&config)?;
            let file = CapturedFile::read(&selected.root, source, MAX_CIPHER)?;
            ensure!(
                file.bytes.as_slice() == ciphertext.as_bytes(),
                "published ciphertext changed before verification; plaintext retained"
            );
            let text = validate_cipher(&file.bytes)?;
            let decoded = secret::decrypt_bytes(text, &config, MAX_FILE)
                .await
                .map_err(|_| {
                    anyhow::anyhow!("verification failed or was cancelled; plaintext retained")
                })?;
            ensure!(
                *decoded == *expected.bytes,
                "ciphertext verification mismatch; plaintext retained"
            );
            written.push(file);
        }
        selected.verify()?;
        for file in plain.iter().chain(&written) {
            file.verify(&selected.root)?;
        }
        for (removed, file) in plain.iter().enumerate() {
            let result = (|| {
                selected.verify_mappings()?;
                for written in &written {
                    written.verify(&selected.root)?;
                }
                crate::persist::external_output(config.shine_dir(), &file.path)?;
                verify_policy(&config)?;
                file.verify(&selected.root)?;
                fs::remove_file(&file.path)?;
                Ok::<_, anyhow::Error>(())
            })();
            result.with_context(|| {
                format!(
                    "plaintext cleanup stopped: {removed} removed; {} and later files retained",
                    escape_controls(&file.path.display().to_string())
                )
            })?;
            println!(
                "Removed plaintext {}",
                escape_controls(&file.path.display().to_string())
            );
        }
    }
    Ok(())
}

/// Explicitly persist selected plaintext; never compile environment sources or launch a child.
pub async fn handle_export(config: &Config, command: &EnvWorkspaceExportCommand) -> Result<()> {
    let selected = Selection::load(
        command.workspace.as_deref(),
        Some(&command.mode),
        &command.file_groups,
    )
    .await?;
    selected.preflight(FileGroupOperation::Export)?;
    if command.dry_run {
        selected.preview(FileGroupOperation::Export, PreviewOutput::Stdout);
        return Ok(());
    }
    selected.preview(FileGroupOperation::Export, PreviewOutput::Stderr);
    platform::prepare(export_inner(
        config,
        &selected,
        command.secret_broker,
        &command.file_groups,
    ))
    .await
}

async fn export_inner(
    config: &Config,
    selected: &Selection,
    broker: bool,
    groups: &[String],
) -> Result<()> {
    let _locks = selected.lock_outputs(config.shine_dir(), FileGroupOperation::Export, false)?;
    selected.preflight(FileGroupOperation::Export)?;
    let (captured, plain) = if broker {
        let captured = capture_files(selected)?;
        let request = file_release_request(selected, groups, &captured)?;
        let mappings = request.released_mappings()?;
        let plain = crate::ssh::file_broker::request(request, false).await?;
        ensure!(
            plain.len() == mappings.len(),
            "incomplete file broker response"
        );
        let mut by_target = mappings
            .into_iter()
            .zip(plain)
            .map(|(m, b)| (selected.root.join(m.target), b))
            .collect::<BTreeMap<_, _>>();
        let plain = selected
            .mappings
            .iter()
            .map(|(_, t)| by_target.remove(t).context("missing released file"))
            .collect::<Result<Vec<_>>>()?;
        (captured, plain)
    } else {
        let mut config = local_cache::load_config(config, &selected.workspace_path).await?;
        let captured = prepare_files(&config, selected)?;
        select_file_backend(&mut config, &captured, None).await?;
        let plain = decrypt_files(&config, &captured).await?;
        (captured, plain)
    };
    selected.preflight(FileGroupOperation::Export)?;
    for file in &captured {
        file.verify(&selected.root)?;
    }
    persist_export(config.shine_dir(), selected, &captured, &plain).await?;
    for (_, target) in &selected.mappings {
        println!(
            "Exported {}",
            escape_controls(&target.display().to_string())
        );
    }
    println!(
        "Exported {} files for mode {}",
        selected.mappings.len(),
        selected.mode
    );
    eprintln!(
        "Warning: exported plaintext files remain on disk; manage or remove them yourself. Do not commit them."
    );
    Ok(())
}

/// Keep rollback armed until every target has been written and all captured inputs rechecked.
async fn persist_export(
    state: &Path,
    selected: &Selection,
    captured: &[CapturedFile],
    plain: &[Zeroizing<Vec<u8>>],
) -> Result<()> {
    let mut materialized = Materialized::new(state, &selected.root);
    let result = async {
        for ((_, target), bytes) in selected.mappings.iter().zip(plain) {
            selected.verify()?;
            for file in captured {
                file.verify(&selected.root)?;
            }
            materialized.create(target, bytes)?;
            platform::sync_cipher_parents(&selected.root, target)?;
            // Permit controlled cancellation to drop the ownership guard between file writes.
            tokio::task::yield_now().await;
        }
        selected.verify()?;
        for file in captured {
            file.verify(&selected.root)?;
        }
        materialized.persist()
    }
    .await;
    if let Err(error) = result {
        if let Err(cleanup) = materialized.cleanup() {
            return Err(error.context(format!(
                "export failed; plaintext may remain because cleanup failed: {cleanup:#}"
            )));
        }
        return Err(error.context("export failed; files created by this export were removed"));
    }
    Ok(())
}

pub async fn handle_run(config: &Config, command: &EnvRunCommand) -> Result<()> {
    let selected = Selection::load(
        command.workspace.as_deref(),
        command.mode.as_deref(),
        &command.file_groups,
    )
    .await?;
    selected.preview(
        FileGroupOperation::Run,
        if command.dry_run {
            PreviewOutput::Stdout
        } else {
            PreviewOutput::Stderr
        },
    );
    selected.preflight(FileGroupOperation::Run)?;
    let explicit = run::select_explicit_values(config, &command.with)?;
    if command.dry_run {
        return Ok(());
    }
    // The synchronous terminal review must remain interruptible. Do it before
    // prepare intercepts SIGINT or acquires locks, using both projects' inputs.
    let (local, preference) = local_cache::load_inputs(config, &selected.workspace_path).await?;
    run::review_explicit_identities(&local, &explicit)?;
    let mut ready = platform::prepare(prepare_run(
        config,
        local,
        &selected,
        explicit,
        command.workspace.as_deref(),
        preference,
    ))
    .await?;
    let result = platform::command_status(
        &command.command,
        &ready.values,
        ready.override_env,
        &ready.explicit,
    )
    .await;
    let cleanup = ready
        .materialized
        .cleanup()
        .context("file-group cleanup failed");
    // Release all locks and captured buffers before an exit-code-preserving process exit.
    drop(ready);
    match result {
        Ok(status) if !status.success() => {
            if let Err(error) = cleanup {
                eprintln!(
                    "File-group cleanup failed: {}",
                    escape_controls(&format!("{error:#}"))
                );
            }
            crate::proc::finish_command_status(status)
        }
        Ok(_) => cleanup,
        Err(error) => {
            if let Err(cleanup) = cleanup {
                eprintln!(
                    "File-group cleanup failed: {}",
                    escape_controls(&format!("{cleanup:#}"))
                );
            }
            Err(error)
        }
    }
}

struct Ready {
    _locks: PathLocks,
    _captured: Vec<CapturedFile>,
    materialized: Materialized,
    values: SensitiveValues,
    explicit: SensitiveValues,
    override_env: bool,
}

impl Drop for Ready {
    fn drop(&mut self) {
        if let Err(error) = self.materialized.cleanup() {
            eprintln!(
                "File-group cleanup failed: {}",
                escape_controls(&format!("{error:#}"))
            );
        }
    }
}

async fn prepare_run(
    caller: &Config,
    mut config: Config,
    selected: &Selection,
    explicit: Vec<(String, crate::env::StoredValue<'_>)>,
    workspace_arg: Option<&Path>,
    preference: local_cache::Preference,
) -> Result<Ready> {
    let _locks = selected.lock_outputs(config.shine_dir(), FileGroupOperation::Run, false)?;
    selected.preflight(FileGroupOperation::Run)?;
    let captured = prepare_files(&config, selected)?;
    let (values, override_process_env) = load_run_values_effective(
        &mut config,
        &selected.workspace_path,
        Some(&selected.mode),
        &captured,
        workspace_arg,
        preference,
    )
    .await?;
    let plain = decrypt_files(&config, &captured).await?;
    let explicit = run::materialize_explicit_values(caller, explicit).await?;
    selected.verify()?;
    for file in &captured {
        file.verify(&selected.root)?;
    }
    let mut materialized = Materialized::new(config.shine_dir(), &selected.root);
    for ((_, target), bytes) in selected.mappings.iter().zip(&plain) {
        materialized.create(target, bytes)?;
    }
    Ok(Ready {
        _locks,
        _captured: captured,
        materialized,
        values,
        explicit,
        override_env: override_process_env,
    })
}

fn validate_cipher(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).context("file ciphertext must be encoded text")?;
    secret::validate_file_ciphertext(text)?;
    Ok(text)
}

/// Capture every ciphertext before invoking any backend; retain zeroizing buffers through publication.
fn prepare_files(config: &Config, selected: &Selection) -> Result<Vec<CapturedFile>> {
    let captured = capture_files(selected)?;
    secret::review_identities(
        config,
        captured.iter().map(|file| {
            std::str::from_utf8(&file.bytes).expect("capture_files validated ciphertext text")
        }),
    )?;
    Ok(captured)
}

pub(super) async fn select_file_backend(
    config: &mut Config,
    files: &[CapturedFile],
    ordinary_sources: Option<&CapturedSources>,
) -> Result<()> {
    if config.hybrid_decrypt_backend.is_none()
        && files.iter().any(|f| f.bytes.starts_with(b"hybrid:"))
    {
        if let Some(sources) = ordinary_sources {
            local_cache::validate_sources(sources)?;
        }
        secret::hybrid::select_for_batch(config).await?;
    }
    Ok(())
}

async fn decrypt_files(
    config: &Config,
    captured: &[CapturedFile],
) -> Result<Vec<Zeroizing<Vec<u8>>>> {
    let mut plain = Vec::new();
    let mut total = 0;
    for file in captured {
        let decoded = secret::decrypt_bytes(
            validate_cipher(&file.bytes)?,
            config,
            MAX_FILE.min(MAX_TOTAL - total),
        )
        .await
        .map_err(|_| anyhow::anyhow!("file decryption failed or was cancelled"))?;
        total += decoded.len();
        ensure!(total <= MAX_TOTAL, "selected plaintext exceeds 64 MiB");
        plain.push(decoded);
    }
    Ok(plain)
}

fn capture_files(selected: &Selection) -> Result<Vec<CapturedFile>> {
    let mut captured = Vec::new();
    let mut cipher_total = 0;
    for (source, _) in &selected.mappings {
        let file = CapturedFile::read(
            &selected.root,
            source,
            MAX_CIPHER.min(MAX_CIPHER_TOTAL - cipher_total),
        )?;
        cipher_total += file.bytes.len();
        captured.push(file);
    }
    for file in &captured {
        validate_cipher(&file.bytes)?;
    }
    Ok(captured)
}

fn file_release_request(
    selected: &Selection,
    groups: &[String],
    captured: &[CapturedFile],
) -> Result<shine_core::runtime::secret_files::FileReleaseRequest> {
    let mut ciphertexts = BTreeMap::new();
    for file in captured {
        ciphertexts.insert(
            file.path
                .strip_prefix(&selected.root)?
                .to_str()
                .context("ciphertext path must be UTF-8")?
                .into(),
            validate_cipher(&file.bytes)?.into(),
        );
    }
    Ok(shine_core::runtime::secret_files::FileReleaseRequest {
        operation: "export".into(),
        workspace_path: selected
            .workspace_path
            .to_str()
            .context("workspace path must be UTF-8")?
            .into(),
        workspace_contents: selected.workspace_bytes.clone(),
        mode: selected.mode.clone(),
        groups: groups.to_vec(),
        release: ciphertexts.keys().cloned().collect(),
        ciphertexts,
        permissions: BTreeMap::new(),
        app: None,
    })
}

pub(crate) async fn capture_release(
    workspace: Option<&Path>,
    mode: &str,
    groups: &[String],
) -> Result<shine_core::runtime::secret_files::FileReleaseRequest> {
    let selected = Selection::load(workspace, Some(mode), groups).await?;
    let captured = capture_files(&selected)?;
    file_release_request(&selected, groups, &captured)
}

#[cfg(test)]
mod export_tests {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Waker},
    };

    struct ExportDir(PathBuf);
    impl Drop for ExportDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn export_after_first_write() -> (ExportDir, impl Future<Output = Result<()>>) {
        let dir = ExportDir(crate::test_support::make_temp_dir("shine-export-rollback").await);
        let root = &dir.0;
        fs::create_dir_all(root.join("existing")).unwrap();
        let path = root.join("shine.workspace.toml");
        fs::write(&path, "version=3\n[env]\ndefault_mode='test'\n[[file_groups.signing.files]]\nsource='one.enc'\ntarget='new/one'\n[[file_groups.signing.files]]\nsource='two.enc'\ntarget='existing/two'\n").unwrap();
        fs::write(root.join("one.enc"), "one").unwrap();
        fs::write(root.join("two.enc"), "two").unwrap();
        let selected = Selection::load(Some(&path), Some("test"), &["signing".into()])
            .await
            .unwrap();
        let captured: Vec<_> = selected
            .mappings
            .iter()
            .map(|(source, _)| CapturedFile::read(&selected.root, source, MAX_CIPHER).unwrap())
            .collect();
        let plain = [Zeroizing::new(vec![0, 255]), Zeroizing::new(Vec::new())];
        let mut future =
            Box::pin(
                async move { persist_export(&selected.root, &selected, &captured, &plain).await },
            );
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert!(root.join("new/one").exists());
        (dir, future)
    }

    #[tokio::test]
    async fn file_export_late_write_failure_rolls_back_only_owned_files() {
        let (dir, future) = export_after_first_write().await;
        // Inject a competing writer after the first target is completely written.
        fs::write(dir.0.join("existing/two"), "winner").unwrap();
        let error = future.await.unwrap_err();
        assert!(format!("{error:#}").contains("files created by this export were removed"));
        assert!(!dir.0.join("new").exists());
        assert_eq!(fs::read(dir.0.join("existing/two")).unwrap(), b"winner");
        assert!(dir.0.join("existing").is_dir());
    }

    #[tokio::test]
    async fn file_export_cancelled_write_future_rolls_back_owned_files() {
        let (dir, future) = export_after_first_write().await;
        drop(future);
        assert!(!dir.0.join("new").exists());
        assert!(dir.0.join("existing").is_dir());
        assert!(!dir.0.join("existing/two").exists());
    }

    #[tokio::test]
    async fn file_export_rollback_retains_replacements_and_reports_residue() {
        let (dir, future) = export_after_first_write().await;
        fs::remove_file(dir.0.join("new/one")).unwrap();
        fs::write(dir.0.join("new/one"), "replacement").unwrap();
        fs::write(dir.0.join("existing/two"), "winner").unwrap();
        let error = future.await.unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(
            diagnostic.contains("plaintext may remain")
                && diagnostic.contains("plaintext target was replaced"),
            "{diagnostic}"
        );
        assert_eq!(fs::read(dir.0.join("new/one")).unwrap(), b"replacement");
        assert_eq!(fs::read(dir.0.join("existing/two")).unwrap(), b"winner");
    }
}
