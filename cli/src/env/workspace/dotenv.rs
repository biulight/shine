//! Dotenv for workspace environments.
use super::WORKSPACE_FORMAT_VERSION;
use super::{
    BTreeMap, BTreeSet, Config, Context, DocumentMut, ENV_SOURCE_FORMAT_VERSION,
    EnvWorkspaceExportFormat, Path, PathBuf, Result, WORKSPACE_FILE, Zeroizing,
    absolute_from_current, bail, compile_export_sources, find_workspace_optional, load_workspace,
    local_cache, resolve_sources, validate_mode, value,
};
use crate::persist::OutputPath;

/// Initialize a workspace by copying conventional dotenv sources into Shine's
/// explicit TOML source format. The original dotenv files are never modified.
pub async fn handle_init_from_dotenv(
    from_dotenv: bool,
    requested_modes: &[String],
    secrets: &[String],
    force: bool,
    dry_run: bool,
) -> Result<()> {
    if !from_dotenv {
        bail!("pass --from-dotenv to initialize from conventional dotenv files");
    }

    let root = std::env::current_dir().context("resolving current directory")?;
    init_from_dotenv_at(&root, requested_modes, secrets, force, dry_run).await
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_export(
    config: &Config,
    format: EnvWorkspaceExportFormat,
    workspace_arg: Option<&Path>,
    mode: &str,
    output: &Path,
    include_secrets: bool,
    force: bool,
    dry_run: bool,
) -> Result<()> {
    if format != EnvWorkspaceExportFormat::Dotenv {
        bail!("files export requires the file-group handler");
    }
    validate_mode(mode)?;
    let workspace_path = find_workspace_optional(workspace_arg)?
        .context("shine.workspace.toml was not found; pass --workspace")?;
    let local_config = if include_secrets && !dry_run {
        local_cache::load_config(config, &workspace_path).await?
    } else {
        local_cache::with_preference(config.clone(), &workspace_path).await?
    };
    let config = &local_config;
    let workspace = load_workspace(&workspace_path).await?;
    let sources = resolve_sources(&workspace_path, &workspace.env.files, mode)?;
    let output = absolute_from_current(output)?;
    // Publication uses the resolved entry. Preserve a trailing separator or "/."
    // as a request for a directory, rather than turning it into a file replacement.
    if !output.file_name().is_some_and(|name| {
        output
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
    }) {
        bail!("invalid export destination {output:?}: expected a file");
    }
    let output_entry = crate::persist::resolved_output_path(&output)
        .with_context(|| format!("resolving export destination {output:?}"))?;
    let destination = export_path_identity(&output_entry)?;
    for input in std::iter::once(&workspace_path).chain(&sources) {
        let source = export_path_identity(input)?;
        if source.starts_with(&destination) || destination.starts_with(&source) {
            bail!("export destination {output:?} conflicts with workspace input {input:?}");
        }
    }
    match tokio::fs::symlink_metadata(&output_entry).await {
        Ok(_) if !force => bail!(
            "{:?} already exists; rerun with --force to replace it",
            output.to_string_lossy()
        ),
        Ok(meta) if meta.is_file() || meta.is_symlink() => {}
        Ok(_) => bail!("cannot replace export destination {output:?}: expected a file"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspecting export destination"),
    }

    let target = (!dry_run)
        .then(|| crate::persist::external_output(config.shine_dir(), &output))
        .transpose()?;
    if let Some(target) = &target {
        anyhow::ensure!(
            target.resolved == output_entry,
            "export destination changed; retry"
        );
    }
    let values = compile_export_sources(&sources, config, include_secrets && !dry_run).await?;
    finish_export(values, mode, target, &output, include_secrets, force).await
}

pub(super) async fn finish_export(
    values: super::SensitiveValues,
    mode: &str,
    target: Option<OutputPath>,
    display_path: &Path,
    include_secrets: bool,
    force: bool,
) -> Result<()> {
    let contents = render_dotenv(&values)?;
    let Some(target) = target else {
        println!(
            "Would export {} non-secret variable(s) for mode {mode} to {:?}. Secrets were not decrypted or counted{}",
            values.len(),
            display_path.to_string_lossy(),
            if include_secrets {
                "; --include-secrets will be applied during actual export."
            } else {
                "."
            }
        );
        return Ok(());
    };
    let write_result = target.write(contents, force, include_secrets).await;
    if let Err(error) = write_result {
        if !force
            && error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists)
        {
            bail!(
                "{:?} already exists; rerun with --force to replace it",
                display_path.to_string_lossy()
            );
        }
        return Err(error);
    }
    println!(
        "Exported {} variables for mode {mode} to {:?}{}",
        values.len(),
        display_path.to_string_lossy(),
        if include_secrets {
            " (including secrets)"
        } else {
            ""
        }
    );
    if include_secrets {
        eprintln!("Warning: the exported file contains plaintext secrets; do not commit it.");
    }
    Ok(())
}

// A missing layer can be reached through a dangling file or directory link.
// Resolve the link's target before reserving the still-absent suffix.
fn export_path_identity(path: &Path) -> Result<PathBuf> {
    let mut candidate = path.to_owned();
    let mut links = BTreeSet::new();
    'resolve: loop {
        match crate::persist::resolved_output_path(&candidate) {
            Ok(entry) => candidate = entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("resolving workspace export path {path:?}"));
            }
        }
        for ancestor in candidate.ancestors() {
            let suffix = candidate.strip_prefix(ancestor)?;
            match std::fs::canonicalize(ancestor) {
                Ok(existing) => {
                    #[cfg(any(windows, target_os = "macos"))]
                    if let Some(text) = suffix.to_str() {
                        use unicode_normalization::UnicodeNormalization;
                        let folded: String =
                            text.nfd().flat_map(char::to_lowercase).nfd().collect();
                        return Ok(existing.join(folded));
                    }
                    return Ok(existing.join(suffix));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if ancestor.is_symlink() {
                        if !links.insert(ancestor.to_owned()) {
                            bail!("cannot resolve cyclic workspace export path {path:?}");
                        }
                        let target = std::fs::read_link(ancestor)?;
                        candidate = ancestor.with_file_name(target).join(suffix);
                        continue 'resolve;
                    }
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("resolving workspace export path {path:?}"));
                }
            }
        }
        bail!("cannot resolve workspace export path {path:?}");
    }
}

pub(super) fn render_dotenv(values: &BTreeMap<String, String>) -> Result<Zeroizing<String>> {
    let mut rendered = Zeroizing::new(String::new());
    for (key, value) in values {
        if value.contains('\0') {
            bail!("{key} contains a NUL byte and cannot be represented in dotenv format");
        }
        // Dotenv readers disagree on escapes and expand dollars even inside quotes
        // (notably Bun/Vite). Fail before publication instead of changing a value.
        if value.contains(['$', '\r']) {
            bail!(
                "{key} contains a dollar sign or carriage return that cannot be exported portably to dotenv; use `shine env run` for this value"
            );
        }
        // Bun treats the closing single quote or backtick as escaped after an odd run.
        let trailing_backslashes = value.len() - value.trim_end_matches('\\').len();
        if !trailing_backslashes.is_multiple_of(2) {
            bail!(
                "{key} ends with an odd number of backslashes and cannot be exported portably to dotenv. Use `shine env run` instead."
            );
        }
        let quote = if !value.contains(['"', '\\']) {
            '"'
        } else if !value.contains('\'') {
            '\''
        } else if !value.contains('`') {
            '`'
        } else {
            bail!("{key} has no safe dotenv quote delimiter; use `shine env run` for this value");
        };
        rendered.push_str(key);
        rendered.push('=');
        rendered.push(quote);
        rendered.push_str(value);
        rendered.push(quote);
        rendered.push('\n');
    }
    Ok(rendered)
}

pub(super) async fn init_from_dotenv_at(
    root: &Path,
    requested_modes: &[String],
    secrets: &[String],
    force: bool,
    dry_run: bool,
) -> Result<()> {
    let modes = dotenv_modes(root, requested_modes)?;
    let mut sources = dotenv_sources(root, &modes);
    let mut planned = Vec::new();
    let requested_secrets: BTreeSet<_> = secrets.iter().cloned().collect();
    for key in &requested_secrets {
        crate::env::validate_env_key(key)?;
    }
    let mut seen_keys = BTreeSet::new();

    sources.retain(|(input, _)| input.is_file());
    check_dotenv_destinations(root, &sources)?;
    for (input, output) in sources {
        let contents = tokio::fs::read_to_string(&input)
            .await
            .with_context(|| format!("reading {}", input.display()))?;
        let values = parse_dotenv(&input, &contents)?;
        seen_keys.extend(values.keys().cloned());
        planned.push((output, render_source(&input, &values, &requested_secrets)));
    }
    if planned.is_empty() {
        bail!("no dotenv files found; expected .env, .env.local, or .env.<mode>");
    }
    for key in &requested_secrets {
        if !seen_keys.contains(key) {
            bail!("--secret {key} was not found in an imported dotenv file");
        }
    }

    let workspace = root.join(WORKSPACE_FILE);
    planned.push((workspace, render_workspace(&modes)));
    for (path, _) in &planned {
        match tokio::fs::symlink_metadata(path).await {
            Ok(_) if !force => bail!(
                "{} already exists; rerun with --force to replace generated files",
                path.display()
            ),
            Ok(meta) if meta.is_file() || meta.is_symlink() => {}
            Ok(_) => bail!("cannot replace import destination {path:?}: expected a file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("inspecting import destination {path:?}"));
            }
        }
    }

    let mut targets = Vec::new();
    if !dry_run {
        let state = crate::config::early_runtime_dir()?;
        for (path, _) in &planned {
            targets.push(crate::persist::external_output(&state, path)?);
        }
    }
    let mut targets = targets.into_iter();
    for (path, contents) in planned {
        let display = path.strip_prefix(root).unwrap_or(&path).display();
        if dry_run {
            println!(
                "Would {} {display}",
                if force {
                    "write (replace if present)"
                } else {
                    "create"
                }
            );
        } else {
            let target = targets.next().context("missing import destination")?;
            let result = target
                .write(Zeroizing::new(contents.into_bytes()), force, true)
                .await;
            if let Err(error) = result {
                if !force
                    && error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists)
                {
                    bail!(
                        "{} already exists; rerun with --force to replace generated files",
                        path.display()
                    );
                }
                return Err(error);
            }
            println!(
                "{} {display}",
                if force {
                    "Wrote (replacing if present)"
                } else {
                    "Created"
                }
            );
        }
    }
    if !requested_secrets.is_empty() {
        println!("Run `shine env secret seal` after configuring an encryption recipient.");
    }
    Ok(())
}

fn check_dotenv_destinations(root: &Path, sources: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut entries = BTreeSet::new();
    for (index, (input, output)) in sources.iter().enumerate() {
        let Some((other_input, other_output)) = sources[..index]
            .iter()
            .find(|(_, other)| other.as_os_str().eq_ignore_ascii_case(output.as_os_str()))
        else {
            continue;
        };
        // Both input lookups succeeded. Their outputs add the same suffix in this
        // directory, so only two distinct directory entries justify two writes.
        if entries.is_empty() {
            for entry in std::fs::read_dir(root).context("checking dotenv source names")? {
                entries.insert(entry?.path());
            }
        }
        if !entries.contains(input) || !entries.contains(other_input) {
            bail!(
                "conflicting dotenv import destinations {other_output:?} and {output:?}. Use one spelling for the mode."
            );
        }
    }
    Ok(())
}

pub(super) fn dotenv_modes(root: &Path, requested: &[String]) -> Result<Vec<String>> {
    let mut modes: BTreeSet<String> = requested.iter().cloned().collect();
    for mode in &modes {
        validate_mode(mode)?;
    }
    if modes.is_empty() {
        for entry in
            std::fs::read_dir(root).with_context(|| format!("reading {}", root.display()))?
        {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            let Some(suffix) = name.strip_prefix(".env.") else {
                continue;
            };
            if suffix == "local" || suffix.ends_with(".shine.toml") {
                continue;
            }
            let mode = suffix.strip_suffix(".local").unwrap_or(suffix);
            if mode.is_empty() || mode.contains('.') {
                continue;
            }
            validate_mode(mode)?;
            modes.insert(mode.to_owned());
        }
    }
    if modes.is_empty() {
        modes.insert("development".to_owned());
    }
    Ok(modes.into_iter().collect())
}

pub(super) fn dotenv_sources(root: &Path, modes: &[String]) -> Vec<(PathBuf, PathBuf)> {
    let mut files = vec![
        (root.join(".env"), root.join(".env.shine.toml")),
        (root.join(".env.local"), root.join(".env.local.shine.toml")),
    ];
    for mode in modes {
        // The shared .env.local entry already covers the base file for mode "local".
        if mode != "local" {
            files.push((
                root.join(format!(".env.{mode}")),
                root.join(format!(".env.{mode}.shine.toml")),
            ));
        }
        files.push((
            root.join(format!(".env.{mode}.local")),
            root.join(format!(".env.{mode}.local.shine.toml")),
        ));
    }
    files
}

pub(super) fn render_workspace(modes: &[String]) -> String {
    let default_mode = &modes[0];
    let rendered_modes = modes
        .iter()
        .map(|mode| format!("\"{mode}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "# Managed by `shine env workspace init --from-dotenv`.\n\
         # Edit the source files below; later files override earlier ones.\n\
         version = {WORKSPACE_FORMAT_VERSION}\n\n\
         [env]\n\
         # Run with: shine env run --mode {default_mode} -- <command>\n\
         modes = [{modes}]\n\
         default_mode = \"{default_mode}\"\n\
         files = [\n\
           \".env.shine.toml\", # shared defaults\n\
           \".env.local.shine.toml\", # local-only overrides; do not commit\n\
           \".env.{{mode}}.shine.toml\", # mode-specific values\n\
           \".env.{{mode}}.local.shine.toml\", # local mode overrides; do not commit\n\
         ]\n\n\
         # Add GPG recipients before sealing values in [secret].\n\
         # [env.encryption]\n\
         # gpg_recipients = [\"alice@example.com\", \"bob@example.com\"]\n",
        modes = rendered_modes,
    )
}

pub(super) fn render_source(
    input: &Path,
    values: &BTreeMap<String, String>,
    secrets: &BTreeSet<String>,
) -> String {
    let mut document = DocumentMut::new();
    document["version"] = value(ENV_SOURCE_FORMAT_VERSION as i64);
    let mut plain = toml_edit::Table::new();
    let mut secret = toml_edit::Table::new();
    for (key, value_text) in values {
        if secrets.contains(key) {
            secret[key] = value(value_text);
        } else {
            plain[key] = value(value_text);
        }
    }
    if !plain.is_empty() {
        document["plain"] = toml_edit::Item::Table(plain);
    }
    if !secret.is_empty() {
        document["secret"] = toml_edit::Item::Table(secret);
    }
    let source_name = input
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("dotenv file");
    let mut contents = format!(
        "# Imported from {source_name}. Keep non-sensitive values in [plain].\n\
         # Move sensitive values to [secret], then run `shine env secret seal`.\n"
    );
    contents.push_str(&document.to_string());
    if secrets.is_empty() {
        contents.push_str(
            "\n# Optional: move sensitive values here, then run `shine env secret seal`.\n[secret]\n",
        );
    }
    contents
}

pub(super) fn parse_dotenv(path: &Path, contents: &str) -> Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for (index, line) in contents.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((key, raw_value)) = line.split_once('=') else {
            bail!(
                "{}:{} is not a KEY=VALUE dotenv entry",
                path.display(),
                index + 1
            );
        };
        let key = key.trim();
        crate::env::validate_env_key(key)
            .with_context(|| format!("{}:{}", path.display(), index + 1))?;
        let value_text = parse_dotenv_value(path, index + 1, raw_value)?;
        values.insert(key.to_owned(), value_text);
    }
    Ok(values)
}

pub(super) fn parse_dotenv_value(path: &Path, line: usize, raw: &str) -> Result<String> {
    let raw = raw.trim();
    let value = if let Some(value) = raw.strip_prefix('\'') {
        parse_quoted_dotenv_value(value, '\'', "single")?
    } else if let Some(value) = raw.strip_prefix('"') {
        let value = parse_quoted_dotenv_value(value, '"', "double")?;
        if value.contains('\\') {
            bail!(
                "{}:{line} uses escaped double-quoted dotenv content; resolve it before importing",
                path.display()
            );
        }
        value
    } else if let Some(value) = raw.strip_prefix('`') {
        parse_quoted_dotenv_value(value, '`', "backtick")?
    } else {
        raw.split_once('#')
            .map(|(value, _)| value)
            .unwrap_or(raw)
            .trim_end()
    };
    if value.contains('$') {
        bail!(
            "{}:{line} uses dotenv interpolation or dollar syntax; resolve it before importing",
            path.display()
        );
    }
    Ok(value.to_owned())
}

pub(super) fn parse_quoted_dotenv_value<'a>(
    raw: &'a str,
    quote: char,
    style: &str,
) -> Result<&'a str> {
    let closing = raw
        .find(quote)
        .with_context(|| format!("unterminated {style}-quoted dotenv value"))?;
    let trailing = raw[closing + quote.len_utf8()..].trim_start();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        bail!("unexpected content after {style}-quoted dotenv value");
    }
    Ok(&raw[..closing])
}
