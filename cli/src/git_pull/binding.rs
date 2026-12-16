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

async fn value(dir: &Path, key: &str) -> Result<Option<String>> {
    let result = git_output(
        dir,
        &[
            "config",
            "--local",
            "--no-includes",
            "--null",
            "--get-all",
            key,
        ],
    )
    .await?;
    if result.status.code() == Some(1) && result.stdout.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        result.status.success(),
        "unable to read managed checkout configuration"
    );
    let mut value =
        String::from_utf8(result.stdout).context("invalid managed checkout configuration")?;
    anyhow::ensure!(
        value.pop() == Some('\0') && !value.contains('\0'),
        "ambiguous managed checkout configuration"
    );
    Ok(Some(value))
}

async fn head(dir: &Path) -> Result<String> {
    let result = git_output(dir, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
    anyhow::ensure!(result.status.success(), "missing managed overlay commit");
    Ok(String::from_utf8(result.stdout)?.trim_end().to_string())
}

async fn origin_matches(dir: &Path, url: &str) -> Result<bool> {
    let Some(actual) = value(dir, "remote.origin.url").await? else {
        return Ok(false);
    };
    Ok(actual == url
        || (cfg!(windows) && Path::new(url).is_absolute() && Path::new(&actual) == Path::new(url)))
}

pub(super) async fn matches(dir: &Path, url: &str, branch: Option<&str>) -> Result<bool> {
    if !origin_matches(dir, url).await? {
        return Ok(false);
    }
    let Some(record) = value(dir, KEY).await? else {
        return Ok(false);
    };
    Ok(record == format!("{}:{}", selector(url, branch)?.as_hex(), head(dir).await?))
}

pub(super) async fn record(dir: &Path, url: &str, branch: Option<&str>) -> Result<()> {
    ensure_managed_checkout(dir).await?;
    anyhow::ensure!(origin_matches(dir, url).await?, MISMATCH);
    let record = format!("{}:{}", selector(url, branch)?.as_hex(), head(dir).await?);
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
    let Some(record) = value(dir, KEY).await? else {
        return Ok(OverlaySource::Unverified);
    };
    let identity = selector(url, branch)?;
    anyhow::ensure!(
        origin_matches(dir, url).await?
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
