//! Machine-local evidence for the selected managed Git overlay.
use super::*;
use shine_core::{
    plan::SnapshotDigestV1,
    runtime::{RealHost, SHELL_OPERATION_JOURNAL_FILE, ShellManifest},
};

const KEY: &str = "shine.overlayBinding";
const MISMATCH: &str = "managed overlay checkout does not match the selected Git source; review the selection and run 'shine preset pull'";

pub(super) fn selector(url: &str, branch: Option<&str>) -> Result<SnapshotDigestV1> {
    let mut digest = SnapshotDigestV1::builder("shine.managed-overlay.v1");
    digest.add_observation("url", url)?;
    if let Some(branch) = branch {
        digest.add_observation("branch", branch)?;
    }
    Ok(digest.finish())
}

async fn checkout_config(dir: &Path) -> Result<Vec<u8>> {
    let result = git_output(
        dir,
        &[
            "config",
            "--local",
            "--no-includes",
            "--null",
            "--get-regexp",
            r"^(shine\.overlaybinding|remote\.origin\.url)$",
        ],
    )
    .await?;
    if result.status.code() == Some(1) && result.stdout.is_empty() {
        return Ok(Vec::new());
    }
    anyhow::ensure!(
        result.status.success() && result.stdout.ends_with(&[0]),
        "unable to read managed checkout configuration"
    );
    Ok(result.stdout)
}

// Git emits key LF value NUL. A valueless key omits LF, and values can contain LF.
// Validate a key only when needed so an unbound checkout can still be inspected.
fn value<'a>(config: &'a [u8], key: &str) -> Result<Option<&'a str>> {
    let mut value = None;
    for record in config.split_inclusive(|b| *b == 0) {
        let mut fields = record[..record.len() - 1].splitn(2, |b| *b == b'\n');
        let name = fields.next().unwrap_or_default();
        anyhow::ensure!(
            matches!(name, b"shine.overlaybinding" | b"remote.origin.url"),
            "invalid managed checkout configuration"
        );
        if name == key.as_bytes() {
            anyhow::ensure!(value.is_none(), "ambiguous managed checkout configuration");
            value = Some(
                std::str::from_utf8(fields.next().unwrap_or_default())
                    .context("invalid managed checkout configuration")?,
            );
        }
    }
    Ok(value)
}

async fn head(dir: &Path) -> Result<String> {
    let result = git_output(dir, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
    anyhow::ensure!(result.status.success(), "missing managed overlay commit");
    Ok(String::from_utf8(result.stdout)?.trim_end().to_string())
}

/// Compare the inputs to Git's earlier validation without starting a process
/// while holding the launch locks. A branch can advance without changing HEAD.
pub(crate) fn local_source_evidence(dir: &Path) -> Result<SnapshotDigestV1> {
    use crate::config::ConfigInput;
    ensure_managed_metadata(dir)?;
    let git = dir.join(".git");
    let required = |name: &str| {
        ConfigInput::capture_sync(&git.join(name))?
            .contents
            .context(MISMATCH)
    };
    let mut digest = SnapshotDigestV1::builder("shine.proxy.managed-source.v1");
    digest.add_observation("config", required("config")?)?;
    let head = required("HEAD")?;
    digest.add_observation("HEAD", &head)?;
    // Ref names may end in Unicode whitespace. Strip only the line ending
    // or the lock-time check could observe a different loose branch.
    fn line(value: &str) -> &str {
        value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(value)
    }
    let direct = |value: &str| {
        let oid = line(value);
        matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
    };
    if !direct(&head) {
        // Standalone managed clones use a direct commit or a branch in the
        // files backend. Never use an unchecked symbolic ref as a local path.
        let reference = line(&head).strip_prefix("ref: ").context(MISMATCH)?;
        anyhow::ensure!(
            reference.starts_with("refs/heads/")
                && !reference.bytes().any(|b| b <= b' ' || b == 0x7f),
            MISMATCH
        );
        let mut path = git.clone();
        let mut parts = reference.split('/').peekable();
        while let Some(part) = parts.next() {
            anyhow::ensure!(
                !part.is_empty() && !part.starts_with('.') && !part.contains(['\\', ':']),
                MISMATCH
            );
            path.push(part);
            if parts.peek().is_some() {
                Config::managed_overlay_present(&path)?;
            }
        }
        if let Some(value) = ConfigInput::capture_sync(&path)?.contents {
            anyhow::ensure!(direct(&value), MISMATCH);
            digest.add_observation("loose", value)?;
        } else {
            digest.add_observation("packed", required("packed-refs")?)?;
        }
    }
    Ok(digest.finish())
}

fn origin_matches(config: &[u8], url: &str) -> Result<bool> {
    let Some(actual) = value(config, "remote.origin.url")? else {
        return Ok(false);
    };
    Ok(actual == url
        || (cfg!(windows) && Path::new(url).is_absolute() && Path::new(actual) == Path::new(url)))
}

pub(super) async fn matches(dir: &Path, url: &str, branch: Option<&str>) -> Result<bool> {
    let config = checkout_config(dir).await?;
    if !origin_matches(&config, url)? {
        return Ok(false);
    }
    let Some(record) = value(&config, "shine.overlaybinding")? else {
        return Ok(false);
    };
    Ok(record == format!("{}:{}", selector(url, branch)?.as_hex(), head(dir).await?))
}

pub(super) async fn record(
    dir: &Path,
    url: &str,
    branch: Option<&str>,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    ensure_managed_checkout(dir).await?;
    anyhow::ensure!(origin_matches(&checkout_config(dir).await?, url)?, MISMATCH);
    let record = format!("{}:{}", selector(url, branch)?.as_hex(), head(dir).await?);
    verify()?;
    run_git(
        dir,
        &["config", "--local", KEY, &record],
        false,
        "record managed overlay binding",
    )
    .await?;
    anyhow::ensure!(matches(dir, url, branch).await?, MISMATCH);
    Ok(())
}

pub(crate) async fn selected_source(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
) -> Result<shine_core::runtime::OverlaySource> {
    use shine_core::runtime::OverlaySource;
    if std::fs::symlink_metadata(dir.join(".git"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(OverlaySource::Unverified);
    }
    ensure_managed_checkout(dir).await?;
    let config = checkout_config(dir).await?;
    let Some(record) = value(&config, "shine.overlaybinding")? else {
        return Ok(OverlaySource::Unverified);
    };
    let identity = selector(url, branch)?;
    anyhow::ensure!(
        origin_matches(&config, url)?
            && record == format!("{}:{}", identity.as_hex(), head(dir).await?),
        MISMATCH
    );
    Ok(OverlaySource::Managed(identity))
}

pub(crate) async fn verified_source(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
) -> Result<SnapshotDigestV1> {
    match selected_source(url, branch, dir).await? {
        shine_core::runtime::OverlaySource::Managed(identity) => Ok(identity),
        _ => bail!(MISMATCH),
    }
}

// Existing launchers can directly name a file in the mirror. Replacing their
// source would deliver code without passing through Shell lifecycle approval.
pub(super) async fn check_consumers(dir: &Path) -> Result<()> {
    let state = dir.parent().context("missing runtime")?;
    anyhow::ensure!(
        std::fs::symlink_metadata(state.join(SHELL_OPERATION_JOURNAL_FILE))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "resolve the pending Shell operation before changing the managed overlay"
    );
    let mirror = crate::persist::resolve_output_directory(dir)?;
    let manifest = ShellManifest::load(&RealHost, state).await?;
    for entry in manifest.entries {
        if entry.source_path.starts_with(dir)
            || crate::persist::resolved_output_path(&entry.source_path)?.starts_with(&mirror)
            || std::fs::canonicalize(&entry.source_path).is_ok_and(|p| p.starts_with(&mirror))
        {
            bail!(
                "an installed Shell command uses the managed overlay directly; uninstall the affected command before changing the managed overlay"
            );
        }
    }
    Ok(())
}
