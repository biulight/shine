mod binding;
pub(crate) mod recovery;
pub(crate) use binding::{local_source_evidence, selected_source, verified_source};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use cap_fs_ext::{DirExt, MetadataExt};
use cap_std::fs::Dir;
use tokio::process::Command;

use crate::colors;
use crate::config::Config;
use crate::output::escape_controls;

// Keep authentication/transport settings, but never let inherited repository
// selectors redirect commands away from the explicitly selected checkout.
fn git_command() -> Command {
    let mut command = crate::proc::tool_command("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        command.env_remove(name);
    }
    command
}

#[derive(Debug, Eq, PartialEq)]
struct PullTarget {
    label: &'static str,
    path: PathBuf,
    root_only: bool,
}

impl PullTarget {
    async fn repository(&self) -> Result<Option<PathBuf>> {
        if !self.root_only {
            return repository_root(&self.path).await;
        }
        let entry = self.path.join(".git");
        let metadata = match tokio::fs::symlink_metadata(&entry).await {
            Ok(meta) if meta.is_dir() || meta.is_file() => meta,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let Some(root) = repository_root(&self.path).await? else {
            return Ok(None);
        };
        let expected = tokio::fs::canonicalize(&self.path).await?;
        // A symlink at R/presets can point directly back to R or its enclosing checkout.
        if tokio::fs::canonicalize(&root).await? != expected
            || tokio::fs::canonicalize(self.path.parent().context("missing state directory")?)
                .await?
                .starts_with(&expected)
            || (metadata.is_file() && !gitfile_belongs_to(&expected).await?)
        {
            return Ok(None);
        }
        Ok(Some(root))
    }
}

// A gitfile can borrow another checkout's HEAD and index even when Git reports
// this directory as the toplevel. Require an independent binding back to it.
async fn gitfile_belongs_to(root: &Path) -> Result<bool> {
    let output = git_output(root, &["rev-parse", "--absolute-git-dir"]).await?;
    anyhow::ensure!(
        output.status.success(),
        "failed to inspect preset Git metadata"
    );
    let git_dir = git_path_output(output.stdout)?;
    let backlink = git_dir.join("gitdir");
    // Linked worktrees record their .git file, possibly relative to the admin directory.
    let (target, expected) = match tokio::fs::symlink_metadata(&backlink).await {
        Ok(meta) if meta.is_file() => (tokio::fs::read(backlink).await?, root.join(".git")),
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Submodules can instead bind the worktree in their local config.
            let config = git_output(
                root,
                &["config", "--local", "--path", "--get", "core.worktree"],
            )
            .await?;
            if !config.status.success() {
                return Ok(false);
            }
            (config.stdout, root.to_path_buf())
        }
        Err(e) => return Err(e.into()),
    };
    let path = git_dir.join(git_path_output(target)?);
    match tokio::fs::canonicalize(path).await {
        Ok(actual) => Ok(actual == expected),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Pull each Git repository that contributes to the effective preset namespace.
pub async fn handle_pull(config: &Config, verbose: bool) -> Result<()> {
    recovery::check_pending(config.shine_dir())?;
    let overlay_git = config.active_overlay_git_source();

    let targets = configured_targets(config);
    let mut repositories = Vec::new();
    let mut seen = HashSet::new();

    for target in targets {
        config.check_manual_directory(&target.path)?;
        match target.repository().await? {
            Some(root) if seen.insert(root.clone()) => repositories.push((target.label, root)),
            Some(root) if verbose => println!(
                "  {} {} ({})",
                colors::dim("skipped"),
                target.label,
                colors::dim(&format!(
                    "same repository: {}",
                    escape_controls(&root.display().to_string())
                ))
            ),
            Some(_) => {}
            None if verbose => println!(
                "  {} {} ({})",
                colors::dim("skipped"),
                target.label,
                colors::dim(&format!(
                    "not a Git repository: {}",
                    escape_controls(&target.path.display().to_string())
                ))
            ),
            None => {}
        }
    }

    if overlay_git.is_none() && repositories.is_empty() {
        println!("{}", colors::dim("Nothing to pull."));
        return Ok(());
    }

    // Validate every fast-forward repository before changing any of them.
    for (label, root) in &repositories {
        check_pull_outputs(config, root).await?;
        ensure_clean(label, root).await?;
        ensure_tracking_branch(label, root).await?;
    }

    println!("{}", colors::bold("Preset Sources"));

    // The shine-managed Git overlay syncs first: cloned on first use, then
    // force-mirrored to the remote tip on every subsequent pull.
    if let Some((url, branch, dir)) = overlay_git {
        sync_overlay_selection(url, branch, dir, verbose, Selection::Pull(config)).await?;
    }

    for (label, root) in repositories {
        if verbose {
            println!(
                "Pulling {label} from {} ...",
                escape_controls(&root.display().to_string())
            );
        }
        Selection::Pull(config).verify().await?;
        let summary = pull_ff_only(config, &root, verbose).await?;
        print_pull_summary(label, &summary);
    }

    Ok(())
}

fn configured_targets(config: &Config) -> Vec<PullTarget> {
    let mut targets = Vec::new();
    if config.is_external_presets {
        targets.push(PullTarget {
            label: "preset source",
            path: config.presets_dir().to_path_buf(),
            root_only: config.allow_missing_presets_root,
        });
    }
    // Only a *manually linked* overlay is fast-forward-pulled here. A
    // shine-managed Git overlay (`presets_overlay_git`) is force-mirrored
    // separately by `sync_managed_overlay` and must never go through the
    // clean-worktree / fast-forward path.
    if let Some(path) = config.presets_overlay_dir_override.as_deref() {
        targets.push(PullTarget {
            label: "overlay source",
            path: path.to_path_buf(),
            root_only: false,
        });
    }
    targets
}

fn git_path_output(stdout: Vec<u8>) -> Result<PathBuf> {
    let path = String::from_utf8(stdout)?;
    // Remove only Git's record terminator; whitespace can belong to the path.
    let Some(path) = path.strip_suffix('\n') else {
        return Ok(PathBuf::from(path));
    };
    #[cfg(windows)]
    let path = path.strip_suffix('\r').unwrap_or(path);
    Ok(PathBuf::from(path))
}

pub(crate) fn git_reports_no_repository(output: &std::process::Output) -> bool {
    if output.status.code() != Some(128) || !output.stdout.is_empty() {
        return false;
    }
    let Ok(message) = std::str::from_utf8(&output.stderr) else {
        return false;
    };
    let message = message.trim();
    if message == "fatal: not a git repository (or any of the parent directories): .git" {
        return true;
    }
    // Git reports discovery stopping at a filesystem boundary on two lines.
    let mut lines = message.lines();
    lines.next().is_some_and(|line| {
        line.strip_prefix("fatal: not a git repository (or any parent up to mount point ")
            .and_then(|path| path.strip_suffix(')'))
            .is_some_and(|path| !path.is_empty())
    }) && lines.next()
        == Some("Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).")
        && lines.next().is_none()
}

async fn repository_paths(path: &Path, flags: &[&str]) -> Result<Option<Vec<u8>>> {
    let output = git_command()
        // This probe classifies Git's non-repository diagnostic.
        .env("LC_ALL", "C")
        .arg("rev-parse")
        .args(flags)
        .current_dir(path)
        .output()
        .await
        .with_context(|| "failed to run git; install Git and ensure it is available in PATH")?;

    if !output.status.success() {
        if git_reports_no_repository(&output) {
            return Ok(None);
        }
        let detail = String::from_utf8_lossy(&output.stderr);
        bail!(
            "failed to inspect Git repository at {}: {}",
            escape_controls(&path.display().to_string()),
            detail.trim()
        );
    }

    Ok(Some(output.stdout))
}

async fn repository_root(path: &Path) -> Result<Option<PathBuf>> {
    repository_paths(path, &["--show-toplevel"])
        .await?
        .map(|output| parse_repository_root(path, output))
        .transpose()
}

fn parse_repository_root(path: &Path, output: Vec<u8>) -> Result<PathBuf> {
    let root = git_path_output(output).context("git returned a non-UTF-8 repository path")?;
    if root.as_os_str().is_empty() {
        bail!(
            "git returned an empty repository root for {}",
            escape_controls(&path.display().to_string())
        );
    }
    Ok(root)
}

// A gitfile can redirect FETCH_HEAD and the index, and a linked worktree
// writes shared refs and objects in a second directory. Inspect both before
// status can refresh the index and again just before invoking pull.
async fn check_pull_outputs(config: &Config, root: &Path) -> Result<()> {
    config.check_manual_directory(root)?;
    for flag in ["--absolute-git-dir", "--git-common-dir"] {
        let output = git_output(root, &["rev-parse", flag]).await?;
        anyhow::ensure!(
            output.status.success(),
            "failed to inspect preset Git metadata"
        );
        let path = git_path_output(output.stdout)?;
        anyhow::ensure!(
            !path.as_os_str().is_empty(),
            "missing preset Git metadata path"
        );
        config.check_manual_directory(&root.join(path))?;
    }
    Ok(())
}

async fn ensure_clean(label: &str, root: &Path) -> Result<()> {
    let output = git_output(root, &["status", "--porcelain=v1", "--untracked-files=all"]).await?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        bail!(
            "failed to inspect {label} repository {}: {}",
            escape_controls(&root.display().to_string()),
            detail.trim()
        );
    }
    if !output.stdout.is_empty() {
        bail!(
            "refusing to pull {label}: Git worktree has uncommitted changes: {}\nCommit, stash, or discard the changes, then run 'shine preset pull' again.",
            escape_controls(&root.display().to_string())
        );
    }
    Ok(())
}

async fn ensure_tracking_branch(label: &str, root: &Path) -> Result<()> {
    let branch = git_output(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await?;
    if !branch.status.success() {
        bail!(
            "refusing to pull {label}: repository is in detached HEAD state: {}",
            escape_controls(&root.display().to_string())
        );
    }

    let upstream = git_output(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await?;
    if !upstream.status.success() {
        let branch = String::from_utf8_lossy(&branch.stdout);
        bail!(
            "refusing to pull {label}: branch '{}' has no upstream: {}",
            branch.trim(),
            escape_controls(&root.display().to_string())
        );
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct PullSummary {
    before: String,
    after: String,
    shortstat: Option<String>,
}

impl PullSummary {
    fn updated(&self) -> bool {
        self.before != self.after
    }
}

async fn pull_ff_only(config: &Config, root: &Path, verbose: bool) -> Result<PullSummary> {
    let before = head_short(root).await?;
    check_pull_outputs(config, root).await?;
    let mut command = git_command();
    command
        .args(["pull", "--ff-only"])
        .current_dir(root)
        .stdin(Stdio::inherit());
    let failure_detail = if verbose {
        let status = command
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .await
            .with_context(|| "failed to run git; install Git and ensure it is available in PATH")?;
        if status.success() {
            None
        } else {
            Some(format!("status {status}"))
        }
    } else {
        let output = command
            .output()
            .await
            .with_context(|| "failed to run git; install Git and ensure it is available in PATH")?;
        if output.status.success() {
            None
        } else {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            Some(
                [stdout.trim(), stderr.trim()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
    };
    if let Some(detail) = failure_detail {
        bail!(
            "Git pull failed in {}: {}\nResolve the Git error, then run 'shine preset pull' again.",
            root.display(),
            detail
        );
    }

    let after = head_short(root).await?;
    let shortstat = if before == after {
        None
    } else {
        let output = git_output(root, &["diff", "--shortstat", &before, &after]).await?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
    .filter(|stat| !stat.is_empty());
    Ok(PullSummary {
        before,
        after,
        shortstat,
    })
}

async fn head_short(root: &Path) -> Result<String> {
    let output = git_output(root, &["rev-parse", "--short=7", "HEAD"]).await?;
    if !output.status.success() {
        bail!("failed to resolve Git HEAD in {}", root.display());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn print_pull_summary(label: &str, summary: &PullSummary) {
    if summary.updated() {
        let stat = summary
            .shortstat
            .as_deref()
            .map(|value| format!("  {}", colors::dim(value)))
            .unwrap_or_default();
        println!(
            "  {}  {} updated  {} → {}{}",
            colors::symbol("✓"),
            label,
            summary.before,
            summary.after,
            stat
        );
    } else {
        println!(
            "  {}  {} {}",
            colors::symbol("✓"),
            label,
            colors::dim("up-to-date")
        );
    }
}

async fn git_output(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    git_command()
        .args(args)
        .current_dir(root)
        .output()
        .await
        .with_context(|| "failed to run git; install Git and ensure it is available in PATH")
}

#[derive(Clone, Copy)]
pub(crate) enum Selection<'a> {
    Pull(&'a Config),
    Link(&'a Config),
}

impl Selection<'_> {
    // A link's preimage is the old selection. A pull must still own the
    // selection it originally read, even after staging or waiting for a lock.
    async fn verify(self) -> Result<()> {
        let (Self::Pull(config) | Self::Link(config)) = self;
        recovery::check_pending(config.shine_dir())?;
        if let Some(input) = config
            .config_inputs
            .iter()
            .find(|input| input.path == config.global_config_path())
        {
            input.verify().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
async fn sync_managed_overlay(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
    verbose: bool,
) -> Result<()> {
    let config = Config::new_for_test(dir.parent().unwrap());
    sync_overlay_selection(url, branch, dir, verbose, Selection::Pull(&config)).await
}

/// Force-mirror a verified same-source checkout after a successful fetch.
/// A different or unverified binding needs a separate clone before publication.
pub(crate) async fn sync_overlay_selection(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
    verbose: bool,
    selection: Selection<'_>,
) -> Result<()> {
    let state = dir.parent().context("missing managed overlay parent")?;
    let (Selection::Link(config) | Selection::Pull(config)) = selection;
    let runtime = config.write_runtime()?;
    selection.verify().await?;
    // Share the lifecycle lock with source delivery, including direct Shell launchers.
    let previous = match tokio::fs::symlink_metadata(dir).await {
        Ok(_) => {
            let operation =
                crate::persist::RegistryWrite::acquire(state, "app-lifecycle.lock").await?;
            selection.verify().await?;
            runtime.verify()?;
            ensure_managed_metadata(dir)?;
            let checkout = crate::lifecycle_plan::directory_handle(dir)?;
            let metadata = crate::lifecycle_plan::directory_handle(&dir.join(".git"))?;
            // Each Git command reopens its working directory. The original lock
            // must still protect this installation and this standalone checkout.
            let verify = || {
                runtime.verify()?;
                operation.held.verify()?;
                ensure_managed_metadata(dir)?;
                anyhow::ensure!(
                    crate::lifecycle_plan::directory_handle(dir)? == checkout
                        && crate::lifecycle_plan::directory_handle(&dir.join(".git"))? == metadata,
                    "managed overlay directory changed; retry"
                );
                Ok(())
            };
            ensure_managed_checkout(dir).await?;
            let matches = binding::matches(dir, url, branch).await?;
            verify()?;
            if matches {
                mirror_managed_overlay(url, branch, dir, verbose, selection, &verify).await?;
                verify()?;
                if let Selection::Link(config) = selection {
                    save_managed_link(config, &operation.held, None).await?;
                }
                return Ok(());
            }
            Some(Dir::open_ambient_dir(dir, cap_std::ambient_authority())?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("inspecting managed overlay directory"),
    };
    binding::check_consumers(dir).await?;
    clone_managed_overlay(url, branch, dir, verbose, previous, selection, &runtime).await
}

fn ensure_managed_metadata(dir: &Path) -> Result<()> {
    // A worktree's .git file can reference another repository. Only a standalone,
    // non-linked checkout is disposable; an ordinary directory can discover its
    // parent's repository, and a symlink can point at unrelated user files.
    for path in [dir.to_path_buf(), dir.join(".git")] {
        let message =
            "managed overlay must be a standalone Git checkout without linked directories";
        anyhow::ensure!(
            Config::managed_overlay_present(&path).context(message)?,
            message
        );
    }
    anyhow::ensure!(
        std::fs::symlink_metadata(dir.join(".git/commondir"))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            && std::fs::symlink_metadata(dir.join(".git/config"))?.is_file(),
        "managed overlay requires standalone Git metadata"
    );
    Ok(())
}

fn parse_metadata_path(output: Vec<u8>) -> Result<PathBuf> {
    let path = git_path_output(output).context("Git returned a non-UTF-8 metadata path")?;
    anyhow::ensure!(
        !path.as_os_str().is_empty(),
        "Git returned incomplete managed checkout paths"
    );
    Ok(path)
}

fn parse_checkout_paths(dir: &Path, paths: &[u8]) -> Result<Option<(PathBuf, PathBuf)>> {
    let mut lines = paths.split_inclusive(|b| *b == b'\n');
    match (lines.next(), lines.next(), lines.next()) {
        (Some(root), Some(git), None) if git.ends_with(b"\n") => Ok(Some((
            parse_repository_root(dir, root.to_vec())?,
            parse_metadata_path(git.to_vec())?,
        ))),
        // Git has no NUL-delimited rev-parse path output. A newline in either
        // directory name requires separate queries to recover exact boundaries.
        (_, _, Some(_)) => Ok(None),
        _ => bail!("Git returned incomplete managed checkout paths"),
    }
}

async fn ensure_managed_checkout(dir: &Path) -> Result<()> {
    ensure_managed_metadata(dir)?;
    let expected = tokio::fs::canonicalize(dir).await?;
    let paths = repository_paths(dir, &["--show-toplevel", "--absolute-git-dir"])
        .await?
        .context("managed overlay is not a Git checkout")?;
    let (root, git_dir) = match parse_checkout_paths(dir, &paths)? {
        Some(pair) => pair,
        None => {
            let root = repository_root(dir)
                .await?
                .context("managed overlay is not a Git checkout")?;
            let git = git_output(dir, &["rev-parse", "--absolute-git-dir"]).await?;
            anyhow::ensure!(
                git.status.success(),
                "managed overlay Git repository escapes its directory"
            );
            (root, parse_metadata_path(git.stdout)?)
        }
    };
    if tokio::fs::canonicalize(root).await? != expected
        || tokio::fs::canonicalize(git_dir).await? != expected.join(".git")
    {
        bail!("managed overlay Git repository escapes its directory");
    }
    Ok(())
}

async fn clone_managed_overlay(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
    verbose: bool,
    previous: Option<Dir>,
    selection: Selection<'_>,
    runtime: &crate::lifecycle_plan::RuntimeDirectory,
) -> Result<()> {
    let parent = dir
        .parent()
        .context("managed overlay path has no parent directory")?;
    dir.to_str()
        .context("managed overlay clone path is not valid UTF-8")?;
    runtime.verify()?;
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("failed to create {}", parent.display()))?;
    runtime.verify()?;

    let root = Dir::open_ambient_dir(parent, cap_std::ambient_authority())?;
    let id = uuid::Uuid::new_v4();
    let name = format!("{}{id}", shine_core::runtime::OVERLAY_STAGE_PREFIX);
    let builder = &mut cap_std::fs::DirBuilder::new();
    #[cfg(unix)]
    cap_std::fs::DirBuilderExt::mode(builder, 0o700);
    root.create_dir_with(&name, builder)?;
    let stage = root.open_dir_nofollow(&name)?;
    let temp = parent.join(&name);

    let mut args: Vec<&str> = vec!["clone", "--depth", "1"];
    if let Some(branch) = branch {
        args.push("--branch");
        args.push(branch);
    }
    args.extend(["--", url, &name]);

    if let Err(err) = run_git(parent, &args, verbose, "clone").await {
        // Git normally removes its partial files. Never recursively clean a name
        // that may have been reused or acquired unrelated contents during clone.
        if verify_clone_stage(&temp, &stage).is_ok() {
            let _ = stage.remove_open_dir();
        }
        return Err(err);
    }

    verify_clone_stage(&temp, &stage)?;
    binding::record(&temp, url, branch, || {
        runtime.verify()?;
        verify_clone_stage(&temp, &stage)
    })
    .await?;
    let after = head_short(&temp).await?;
    runtime.verify()?;
    let operation = crate::persist::RegistryWrite::acquire(parent, "app-lifecycle.lock").await?;
    let verify_owner = || {
        runtime.verify()?;
        operation.held.verify()
    };
    binding::check_consumers(dir).await?;
    verify_owner()?;
    verify_clone_stage(&temp, &stage)?;
    let destination = dir.file_name().context("missing managed overlay name")?;
    selection.verify().await?;
    let staged_identity = stage.dir_metadata()?;
    let switch = if previous.is_some() || matches!(selection, Selection::Link(_)) {
        anyhow::ensure!(
            destination == "overlay",
            "unexpected managed overlay destination"
        );
        #[cfg(test)]
        tests::pause_switch(parent, "before-journal");
        // Serialize the configuration digest and journal publication with
        // migration. Release the configuration lock before moving either checkout or running Git.
        let (Selection::Pull(config) | Selection::Link(config)) = selection;
        let guard = config
            .config_target(&config.global_config_path())?
            .lock_tracked(&operation.held)
            .await?;
        selection.verify().await?;
        Some(
            recovery::Switch::begin(
                config,
                &root,
                id,
                previous.as_ref(),
                &stage,
                binding::selector(url, branch)?,
                guard,
            )
            .await?,
        )
    } else {
        None
    };
    // Windows disallows moving a directory while its handle is open.
    drop(stage);
    let replacing = previous.is_some();
    let result: Result<()> = async {
        if let Some(previous) = previous {
            verify_clone_stage(dir, &previous)?;
            drop(previous);
            let backup = switch.as_ref().context("missing switch evidence")?.backup();
            verify_owner()?;
            publish_clone(&root, "overlay", backup.as_ref())?;
            #[cfg(test)]
            tests::pause_switch(parent, "retired");
        }
        verify_clone_identity(&temp, &staged_identity)?;
        verify_owner()?;
        publish_clone(&root, &name, destination)
            .context("failed to move cloned overlay into place")?;
        verify_clone_identity(dir, &staged_identity)?;
        #[cfg(test)]
        tests::pause_switch(parent, "published");
        if let Selection::Link(config) = selection {
            save_managed_link(config, &operation.held, switch.as_ref()).await?;
            #[cfg(test)]
            tests::pause_switch(parent, "saved");
        } else {
            verified_source(url, branch, dir).await?;
        }
        Ok(())
    }
    .await;
    if let Some(switch) = switch {
        if let Err(error) = result {
            switch
                .restore(parent, &root, verify_owner)
                .await
                .with_context(|| format!("{error:#}; run 'shine preset pull' to recover"))?;
            return Err(error);
        }
        switch
            .finish_published(parent, &root, verify_owner)
            .context("cannot retire overlay switch; run 'shine preset pull' to recover")?;
        if replacing {
            println!(
                "  Previous overlay preserved at {}",
                escape_controls(&parent.join(switch.backup()).display().to_string())
            );
            println!("  Review development trust for commands using the new overlay.");
        }
    } else {
        result?;
    }
    println!("  {}  overlay source cloned  {after}", colors::symbol("✓"));
    Ok(())
}

// Git runs under the App lock. Only local checks may run under the final
// configuration lock, including the verification after private staging.
async fn save_managed_link(
    config: &Config,
    held: &shine_core::runtime::HeldLocks,
    switch: Option<&recovery::Switch>,
) -> Result<()> {
    let (url, branch, dir) = config
        .overlay_git_source()
        .context("missing overlay selection")?;
    let identity = Dir::open_ambient_dir(dir, cap_std::ambient_authority())?.dir_metadata()?;
    let evidence = local_source_evidence(dir)?;
    verified_source(url, branch, dir).await?;
    let target = config.config_target(config.config_path())?;
    let guard = target.lock_tracked(held).await?;
    let guard = match switch {
        Some(switch) => guard.for_switch(switch),
        None => guard,
    };
    let dir = dir.to_owned();
    config
        .save_locked_checked(&guard, move || {
            verify_clone_identity(&dir, &identity)?;
            anyhow::ensure!(
                local_source_evidence(&dir)? == evidence,
                "overlay source changed; retry the command"
            );
            Ok(())
        })
        .await
}

async fn mirror_managed_overlay(
    url: &str,
    branch: Option<&str>,
    dir: &Path,
    verbose: bool,
    selection: Selection<'_>,
    verify: &impl Fn() -> Result<()>,
) -> Result<()> {
    ensure_managed_checkout(dir).await?;
    let selected = branch.unwrap_or("HEAD");
    let before = head_short(dir).await?;

    verify()?;
    // Fetch first, reset only on success: an unreachable remote leaves the
    // existing checkout intact and usable.
    run_git(
        dir,
        &["fetch", "--depth", "1", "--", url, selected],
        verbose,
        "fetch",
    )
    .await
    .with_context(|| format!("failed to fetch managed overlay from {url}"))?;
    ensure_managed_checkout(dir).await?;
    anyhow::ensure!(
        binding::matches(dir, url, branch).await?,
        "managed overlay changed during fetch"
    );
    selection.verify().await?;
    verify()?;
    run_git(dir, &["reset", "--hard", "FETCH_HEAD"], verbose, "reset").await?;
    #[cfg(test)]
    let _ = tests::AFTER_RESET.try_with(|swap| swap());
    // This verified standalone checkout is a disposable mirror. Include ignored
    // files and nested repositories so stale local overrides cannot remain active.
    selection.verify().await?;
    verify()?;
    run_git(dir, &["clean", "-ffdx"], verbose, "clean").await?;
    verify()?;
    binding::record(dir, url, branch, verify).await?;

    let after = head_short(dir).await?;
    let shortstat = if before == after {
        None
    } else {
        let output = git_output(dir, &["diff", "--shortstat", &before, &after]).await?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
    .filter(|stat| !stat.is_empty());
    print_pull_summary(
        "overlay source",
        &PullSummary {
            before,
            after,
            shortstat,
        },
    );
    Ok(())
}

fn verify_clone_stage(path: &Path, stage: &Dir) -> Result<()> {
    verify_clone_identity(path, &stage.dir_metadata()?)
}

fn verify_clone_identity(path: &Path, held: &cap_std::fs::Metadata) -> Result<()> {
    anyhow::ensure!(
        Config::managed_overlay_present(path)?,
        "clone staging directory disappeared"
    );
    let current = Dir::open_ambient_dir(path, cap_std::ambient_authority())?.dir_metadata()?;
    anyhow::ensure!(
        (current.dev(), current.ino()) == (held.dev(), held.ino()),
        "clone staging directory changed"
    );
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::persist::rename_exclusive as publish_clone;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn publish_clone(root: &Dir, source: &str, dest: &std::ffi::OsStr) -> std::io::Result<()> {
    match root.symlink_metadata(dest) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => root.rename(source, root, dest),
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) => Err(e),
    }
}

/// Run a git command, inheriting stdin and (when verbose) stdout/stderr, and
/// bail with captured output on a non-zero exit.
async fn run_git(cwd: &Path, args: &[&str], verbose: bool, action: &str) -> Result<()> {
    let mut command = git_command();
    command.args(args).current_dir(cwd).stdin(Stdio::inherit());
    let failure_detail = if verbose {
        let status = command
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .await
            .with_context(|| "failed to run git; install Git and ensure it is available in PATH")?;
        if status.success() {
            None
        } else {
            Some(format!("status {status}"))
        }
    } else {
        let output = command
            .output()
            .await
            .with_context(|| "failed to run git; install Git and ensure it is available in PATH")?;
        if output.status.success() {
            None
        } else {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            Some(
                [stdout.trim(), stderr.trim()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
    };
    if let Some(detail) = failure_detail {
        bail!("git {action} failed: {detail}");
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::test_overlay;

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    pub(super) fn pause_switch(state: &Path, phase: &str) {
        // Run the second process at an exact boundary in the same isolated runtime.
        let role = std::env::var("SHINE_TEST_SWITCH_PHASE");
        let competitor = match (role.as_deref(), phase) {
            (Ok("migration-first"), "before-journal") => Some("migrate"),
            (Ok("migration-first"), "digest") => panic!("recorded a stale selection"),
            (Ok("journal-first"), "digest") => Some("compete"),
            (Ok("lost-app-lock"), "published") | (Ok("lost-before-retire"), "saved") => {
                // Keep a different owner on the new lock until this child exits.
                static OWNER: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
                let lock = state.join("app-lifecycle.lock");
                std::fs::rename(&lock, state.join("old-app.lock")).unwrap();
                let owner = std::fs::File::create_new(&lock).unwrap();
                owner.try_lock().unwrap();
                OWNER.set(owner).unwrap();
                None
            }
            (Ok("late-save-failure"), "published") => {
                let lock = state.join("config-write.lock");
                std::fs::rename(&lock, state.join("original-lock")).unwrap();
                std::fs::create_dir(lock).unwrap();
                None
            }
            (Ok("replaced-journal"), "published") => {
                std::fs::write(state.join(".shine-overlay-clone-switch.json"), "changed").unwrap();
                None
            }
            (Ok("journal-first"), "published") => {
                // The short lock must be gone before Git verification starts.
                let probe = std::fs::File::options()
                    .write(true)
                    .open(state.join("config-write.lock"))
                    .unwrap();
                probe
                    .try_lock()
                    .expect("configuration lock retained across Git");
                // Exercise the journal check once the short lock is gone.
                state
                    .join("contended")
                    .exists()
                    .then_some("blocked-migration")
            }
            _ => None,
        };
        if let Some(competitor) = competitor {
            let result = StdCommand::new(std::env::current_exe().unwrap())
                .arg("killed_overlay_switch_at_directory_and_config_boundaries")
                .env("SHINE_TEST_SWITCH_PHASE", competitor)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        }
        if role.as_deref() == Ok(phase) {
            std::fs::write(state.join("checkpoint"), phase).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(60));
            panic!("parent did not terminate the test process");
        }
    }

    fn switch_children(root: &Path) -> impl Fn(&str) -> StdCommand + Copy + '_ {
        // Both migration competitors and the retry inherit this working directory.
        std::fs::write(root.join("shine.config.toml"), "").unwrap();
        std::fs::write(root.join("shine.workspace.toml"), "version=2\n").unwrap();
        move |role| {
            let mut cmd = StdCommand::new(std::env::current_exe().unwrap());
            cmd.arg("killed_overlay_switch_at_directory_and_config_boundaries")
                .current_dir(root)
                .env("HOME", root)
                .env("USERPROFILE", root)
                .env_remove("SHINE_PRESETS")
                .env_remove("SUDO_USER")
                .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("SHINE_CONFIG_DIR", root.join("state"))
                .env("SHINE_TEST_SWITCH_PHASE", role)
                .env("SHINE_TEST_SWITCH_URL", root.join("second"));
            cmd
        }
    }

    #[test]
    fn overlay_switch_migration_retry_preserves_parent_files() {
        use std::fs;
        let parent = temp_dir("switch-parent");
        let root = parent.join("work");
        let state = root.join("state");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("config.toml"), "schema_version=2\n").unwrap();
        let project = parent.join("shine.config.toml");
        let workspace = parent.join("shine.workspace.toml");
        fs::write(&project, "gpg_key_id='parent'\n").unwrap();
        fs::write(&workspace, "version=1\n").unwrap();
        let child = switch_children(&root);
        let retry = child("migrate").output().unwrap();
        assert!(retry.status.success(), "{retry:?}");
        assert!(read_text(state.join("config.toml")).contains("last_cleared_schema_version"));
        assert_eq!(fs::read(project).unwrap(), b"gpg_key_id='parent'\n");
        assert_eq!(fs::read(workspace).unwrap(), b"version=1\n");
        fs::remove_dir_all(parent).unwrap();
    }

    #[tokio::test]
    async fn killed_overlay_switch_at_directory_and_config_boundaries() {
        use std::{
            fs,
            time::{Duration, Instant},
        };
        if let Some(role) = std::env::var_os("SHINE_TEST_SWITCH_PHASE") {
            let config = Config::load_global_runtime_for_dry_run().await.unwrap();
            if role == "compete" {
                // If the old protocol leaves the digest unprotected, force a
                // real migration to finish before journal publication resumes.
                recovery::check_pending(config.shine_dir()).unwrap();
                crate::state::handle_migrate(&config, true).await.unwrap();
                let probe = fs::File::options()
                    .create(true)
                    .read(true)
                    .append(true)
                    .open(config.shine_dir().join("config-write.lock"))
                    .unwrap();
                match probe.try_lock() {
                    Ok(()) => {
                        drop(probe);
                        crate::state::handle_migrate(&config, false).await.unwrap();
                    }
                    Err(fs::TryLockError::WouldBlock) => {
                        fs::write(config.shine_dir().join("contended"), "").unwrap();
                    }
                    Err(error) => panic!("{error}"),
                }
            } else if role == "blocked-migration" {
                let preview = crate::state::handle_migrate(&config, true).await;
                let apply = crate::state::handle_migrate(&config, false).await;
                for outcome in [apply, preview] {
                    let error = outcome.unwrap_err();
                    assert!(
                        format!("{error:#}").contains("shine preset pull"),
                        "{error:#}"
                    );
                }
            } else if role == "migrate" {
                crate::state::handle_migrate(&config, false).await.unwrap();
            } else if role == "changed-head" {
                let error = recovery::recover(&config).await.unwrap_err();
                assert!(
                    error.to_string().contains("switch evidence changed"),
                    "{error:#}"
                );
                assert!(recovery::check_pending(config.shine_dir()).is_err());
            } else if role == "recover" || role == "parked" || role == "restored" {
                assert!(recovery::recover(&config).await.unwrap());
                assert!(!recovery::recover(&config).await.unwrap());
            } else {
                let url = std::env::var("SHINE_TEST_SWITCH_URL").unwrap();
                let updated = config.with_presets_overlay_git(Some(url.clone()), None);
                let result = sync_overlay_selection(
                    &url,
                    None,
                    &updated.shine_dir().join("overlay"),
                    false,
                    Selection::Link(&updated),
                )
                .await;
                if role == "lost-app-lock" || role == "lost-before-retire" {
                    assert!(result.is_err(), "{result:?}");
                    assert!(
                        recovery::check_pending(updated.shine_dir()).is_err(),
                        "removed journal without App lock"
                    );
                } else if role == "late-save-failure" {
                    let error = result.unwrap_err();
                    assert!(format!("{error:#}").contains("lock"), "{error:#}");
                } else if role == "replaced-journal" {
                    assert!(result.is_err());
                } else if role == "migration-first" {
                    let error = result.unwrap_err();
                    assert!(
                        format!("{error:#}").contains("configuration changed"),
                        "{error:#}"
                    );
                } else {
                    result.unwrap();
                }
            }
            return;
        }
        for phase in [
            "lost-app-lock",
            "lost-before-retire",
            "late-save-failure",
            "replaced-journal",
            "journal-first",
            "migration-first",
            "retired",
            "published",
            "saved",
        ] {
            let root = temp_dir("killed-switch");
            let state = root.join("state");
            let first = root.join("first");
            let second = root.join("second");
            init_repo(&first);
            init_repo(&second);
            fs::write(second.join("preset.txt"), b"two\n").unwrap();
            git(&second, &["commit", "-qam", "replacement"]);
            let dir = state.join("overlay");
            let first_url = first.to_str().unwrap();
            sync_managed_overlay(first_url, None, &dir, false)
                .await
                .unwrap();
            fs::write(
                state.join("config.toml"),
                format!(
                    "schema_version=2\npresets_overlay_git={}\n",
                    toml::Value::String(first_url.into())
                ),
            )
            .unwrap();
            fs::write(dir.join("local"), "kept").unwrap();
            fs::write(root.join("gitconfig"), "").unwrap();
            let child = switch_children(&root);
            let interrupt = |phase: &str| {
                let mut switching = child(phase).spawn().unwrap();
                let until = Instant::now() + Duration::from_secs(30);
                while !state.join("checkpoint").exists() {
                    assert!(
                        switching.try_wait().unwrap().is_none(),
                        "switch stopped before {phase}"
                    );
                    if Instant::now() > until {
                        switching.kill().unwrap();
                        switching.wait().unwrap();
                        panic!("no checkpoint at {phase}");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                switching.kill().unwrap();
                assert!(!switching.wait().unwrap().success());
                fs::remove_file(state.join("checkpoint")).unwrap();
            };
            if matches!(phase, "lost-app-lock" | "lost-before-retire") {
                let before = fs::read(state.join("config.toml")).unwrap();
                let result = child(phase).output().unwrap();
                assert!(state.join("old-app.lock").is_file(), "{result:?}");
                assert!(result.status.success(), "{result:?}");
                assert_origin(&dir, &second).await;
                let saved = phase == "lost-before-retire";
                assert_eq!(
                    fs::read(state.join("config.toml")).unwrap() != before,
                    saved
                );
                let recovered = child("recover").output().unwrap();
                assert!(recovered.status.success(), "{recovered:?}");
                recovery::check_pending(&state).unwrap();
                assert_origin(&dir, if saved { &second } else { &first }).await;
                if !saved {
                    assert_eq!(read_text(dir.join("local")), "kept");
                }
                fs::remove_dir_all(root).unwrap();
                continue;
            }
            if phase == "late-save-failure" {
                let before = fs::read(state.join("config.toml")).unwrap();
                let result = child(phase).output().unwrap();
                assert!(result.status.success(), "{result:?}");
                assert!(state.join("original-lock").is_file());
                recovery::check_pending(&state).unwrap();
                assert_eq!(fs::read(state.join("config.toml")).unwrap(), before);
                assert_origin(&dir, &first).await;
                assert_eq!(read_text(dir.join("local")), "kept");
                fs::remove_dir_all(root).unwrap();
                continue;
            }
            if phase == "replaced-journal" {
                let before = fs::read(state.join("config.toml")).unwrap();
                let result = child(phase).output().unwrap();
                assert!(result.status.success(), "{result:?}");
                assert_eq!(fs::read(state.join("config.toml")).unwrap(), before);
                assert!(recovery::check_pending(&state).is_err());
                fs::remove_dir_all(root).unwrap();
                continue;
            }
            if matches!(phase, "journal-first" | "migration-first") {
                let result = child(phase).output().unwrap();
                assert!(result.status.success(), "{result:?}");
                recovery::check_pending(&state).unwrap();
                let migrated =
                    read_text(state.join("config.toml")).contains("last_cleared_schema_version");
                if phase == "migration-first" {
                    assert!(migrated);
                    assert_origin(&dir, &first).await;
                    assert_eq!(read_text(dir.join("local")), "kept");
                } else {
                    assert!(!migrated);
                    assert!(state.join("contended").is_file());
                    assert_origin(&dir, &second).await;
                    let retry = child("migrate").output().unwrap();
                    assert!(retry.status.success(), "{retry:?}");
                    assert!(
                        read_text(state.join("config.toml"))
                            .contains("last_cleared_schema_version")
                    );
                }
                fs::remove_dir_all(root).unwrap();
                continue;
            }
            interrupt(phase);
            let project = root.join("shine.config.toml");
            if phase != "saved" {
                let user = fs::read(state.join("config.toml")).unwrap();
                fs::write(&project, "gpg_key_id='project'\n").unwrap();
                let result = child("blocked-migration").output().unwrap();
                assert!(result.status.success(), "{result:?}");
                assert_eq!(fs::read(state.join("config.toml")).unwrap(), user);
                assert_eq!(read_text(&project), "gpg_key_id='project'\n");
                assert!(!root.join(".shine.config.toml.shine.lock").exists());
            }
            fs::rename(&first, root.join("offline-a")).unwrap();
            fs::rename(&second, root.join("offline-b")).unwrap();
            if phase == "published" {
                // Kill recovery twice more, on both sides of the old tree's return.
                interrupt("parked");
                assert!(!dir.exists());
                interrupt("restored");
                assert_eq!(read_text(dir.join("local")), "kept");
            }
            if phase == "saved" {
                let head = dir.join(".git/HEAD");
                let original = fs::read(&head).unwrap();
                let result = child("changed-head").output().unwrap();
                assert!(result.status.success(), "{result:?}");
                assert_ne!(fs::read(&head).unwrap(), original);
                fs::write(head, original).unwrap();
            }
            let result = child("recover").output().unwrap();
            assert!(result.status.success(), "{result:?}");
            if phase != "saved" {
                assert_origin(&dir, &first).await;
                assert_eq!(read_text(dir.join("local")), "kept");
                let result = child("migrate").output().unwrap();
                assert!(result.status.success(), "{result:?}");
                assert!(read_text(&project).contains("gpg_recipients"));
                assert!(
                    read_text(state.join("config.toml")).contains("last_cleared_schema_version")
                );
            } else {
                assert_origin(&dir, &second).await;
                assert_eq!(read_text(dir.join("preset.txt")), "two\n");
                assert!(
                    fs::read_dir(&state)
                        .unwrap()
                        .flatten()
                        .any(|e| e.path().join("local").is_file())
                );
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("shine-git-pull-{name}-{}", uuid::Uuid::new_v4()))
    }

    fn external_base_config(state: &Path) -> Config {
        let mut config = Config::new_for_test(state);
        config.is_external_presets = true;
        config
    }

    fn read_text(path: impl AsRef<Path>) -> String {
        std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = StdCommand::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init"]);
        git(dir, &["config", "user.name", "Shine Tests"]);
        git(dir, &["config", "user.email", "shine@example.invalid"]);
        std::fs::write(dir.join("preset.txt"), "one\n").unwrap();
        git(dir, &["add", "preset.txt"]);
        git(dir, &["commit", "-m", "initial"]);
    }

    pub(crate) async fn test_overlay(mirror: &Path) {
        init_repo(mirror);
        git(mirror, &["remote", "add", "origin", "fixture"]);
        binding::record(mirror, "fixture", None, || Ok(()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_rejects_duplicate_and_multiline_bindings() {
        let root = temp_dir("binding");
        test_overlay(&root).await;
        let config = root.join(".git/config");
        let original = std::fs::read(&config).unwrap();
        for key in ["remote.origin.url", "shine.overlayBinding"] {
            git(&root, &["config", "--add", key, "fixture"]);
            let error = verified_source("fixture", None, &root).await.unwrap_err();
            assert!(
                error.to_string().contains("ambiguous managed checkout"),
                "{error}"
            );
            std::fs::write(&config, &original).unwrap();
        }
        git(
            &root,
            &[
                "config",
                "remote.origin.url",
                "fixture\nshine.overlaybinding\nother",
            ],
        );
        assert!(verified_source("fixture", None, &root).await.is_err());
        git(&root, &["config", "--unset", "shine.overlayBinding"]);
        assert!(matches!(
            selected_source("fixture", None, &root).await.unwrap(),
            shine_core::runtime::OverlaySource::Unverified
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn managed_overlay_keeps_newlines_in_repository_paths() {
        let root = temp_dir("two\nlines");
        test_overlay(&root).await;
        verified_source("fixture", None, &root).await.unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn prepared_source_rechecks_managed_head_with_unchanged_tree_and_git_config() {
        let state = temp_dir("approval-head");
        let mirror = state.join("overlay");
        test_overlay(&mirror).await;
        let url = "fixture";
        let config =
            external_base_config(&state).with_presets_overlay_git(Some(url.to_owned()), None);
        std::fs::create_dir(config.presets_dir()).unwrap();
        let runtime = crate::core_runtime::from_config(&config).await.unwrap();
        let sources =
            crate::core_runtime::LifecycleSources::prepared(&config, &runtime, false).unwrap();
        sources.verify().await.unwrap();
        let before = read_text(mirror.join(".git/config"));
        git(&mirror, &["commit", "--allow-empty", "-m", "same content"]);
        assert_eq!(read_text(mirror.join(".git/config")), before);
        let error = sources.verify().await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the selected Git source")
        );
        std::fs::remove_dir_all(state).unwrap();
    }

    #[tokio::test]
    async fn mirror_pull_rejects_external_git_metadata_before_fetch() {
        let root = temp_dir("metadata");
        let origin = root.join("origin");
        init_repo(&origin);
        let state = root.join("state");
        let mirror = state.join("overlay");
        std::fs::create_dir_all(&mirror).unwrap();
        let config = external_base_config(&state);
        let gitdir = mirror.join("gitdir");
        git(
            &root,
            &[
                "clone",
                "--separate-git-dir",
                gitdir.to_str().unwrap(),
                origin.to_str().unwrap(),
                config.presets_dir().to_str().unwrap(),
            ],
        );
        let result = handle_pull(&config, false).await;
        let fetched = gitdir.join("FETCH_HEAD").exists();
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err() && !fetched, "{result:?}, fetched={fetched}");
    }

    #[test]
    fn managed_checkout_paths_preserve_git_diagnostics_and_record_boundaries() {
        let dir = Path::new("overlay");
        for (output, message) in [
            (
                &b"\xff\nrepo/.git\n"[..],
                "git returned a non-UTF-8 repository path",
            ),
            (
                &b"repo\n\xff\n"[..],
                "Git returned a non-UTF-8 metadata path",
            ),
        ] {
            let error = parse_checkout_paths(dir, output).unwrap_err();
            assert_eq!(error.to_string(), message);
            assert!(error.is::<std::string::FromUtf8Error>());
        }
        for incomplete in [&b""[..], b"repo\n", b"repo\n.git", b"\n.git\n", b"repo\n\n"] {
            assert!(parse_checkout_paths(dir, incomplete).is_err());
        }
        assert_eq!(
            parse_checkout_paths(dir, b"repo \nrepo /.git\n").unwrap(),
            Some((PathBuf::from("repo "), PathBuf::from("repo /.git")))
        );
        assert_eq!(
            parse_checkout_paths(dir, b"a\nb\na\nb/.git\n").unwrap(),
            None
        );
    }

    #[test]
    fn git_path_output_removes_only_the_record_terminator() {
        for (output, expected) in [
            ("repo\n", "repo"),
            ("repo", "repo"),
            ("repo \t\u{2003}\n", "repo \t\u{2003}"),
            ("\n", ""),
        ] {
            assert_eq!(
                git_path_output(output.as_bytes().to_vec()).unwrap(),
                PathBuf::from(expected)
            );
        }
        #[cfg(unix)]
        for path in ["repo\n", "repo\r", "repo\r\n"] {
            assert_eq!(
                git_path_output(format!("{path}\n").into_bytes()).unwrap(),
                PathBuf::from(path)
            );
        }
        #[cfg(windows)]
        assert_eq!(
            git_path_output(b"repo\r\n".to_vec()).unwrap(),
            PathBuf::from("repo")
        );
        assert!(git_path_output(vec![0xff, b'\n']).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repository_root_preserves_directory_whitespace() {
        let root = temp_dir("root-whitespace");
        for suffix in [" ", "\t", "\n", "\r", "\u{2003}"] {
            let dir = root.join(format!("selected{suffix}"));
            init_repo(&dir);

            assert_eq!(
                repository_root(&dir).await.unwrap(),
                Some(std::fs::canonicalize(&dir).unwrap()),
                "directory suffix: {suffix:?}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    fn clone_whitespace_neighbors(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let source = root.join("source");
        let selected = root.join("selected ");
        let neighbor = root.join("selected");
        init_repo(&source);
        for dir in [&selected, &neighbor] {
            git(
                root,
                &["clone", source.to_str().unwrap(), dir.to_str().unwrap()],
            );
        }
        (source, selected, neighbor)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pull_updates_whitespace_path_without_touching_neighbor() {
        for verbose in [false, true] {
            let root = temp_dir("pull-whitespace");
            let (source, selected, neighbor) = clone_whitespace_neighbors(&root);
            let neighbor_head = head_short(&neighbor).await.unwrap();
            std::fs::write(source.join("preset.txt"), "two\n").unwrap();
            git(&source, &["commit", "-am", "update"]);
            let state = root.join("state");
            std::fs::create_dir_all(state.join("presets")).unwrap();
            let config = Config::new_for_test(&state)
                .with_presets_overlay_dir_override(Some(selected.clone()));

            handle_pull(&config, verbose).await.unwrap();

            assert_eq!(read_text(selected.join("preset.txt")), "two\n");
            assert_eq!(
                head_short(&selected).await.unwrap(),
                head_short(&source).await.unwrap()
            );
            assert_eq!(read_text(neighbor.join("preset.txt")), "one\n");
            assert_eq!(head_short(&neighbor).await.unwrap(), neighbor_head);
            assert!(!neighbor.join(".git/FETCH_HEAD").exists());
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pull_checks_selected_whitespace_path_before_fetch() {
        let root = temp_dir("dirty-whitespace");
        let (_, selected, neighbor) = clone_whitespace_neighbors(&root);
        std::fs::write(selected.join("preset.txt"), "user changes\n").unwrap();
        let state = root.join("state");
        std::fs::create_dir_all(state.join("presets")).unwrap();
        let config =
            Config::new_for_test(&state).with_presets_overlay_dir_override(Some(selected.clone()));

        let error = handle_pull(&config, false).await.unwrap_err();

        assert!(error.to_string().contains("uncommitted changes"));
        assert_eq!(read_text(selected.join("preset.txt")), "user changes\n");
        assert_eq!(read_text(neighbor.join("preset.txt")), "one\n");
        for dir in [&selected, &neighbor] {
            assert!(!dir.join(".git/FETCH_HEAD").exists());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn managed_overlay_preserves_whitespace_checkout_identity() {
        let root = temp_dir("managed-whitespace");
        let source = root.join("source");
        let selected = root.join("selected ");
        let neighbor = root.join("selected");
        init_repo(&source);
        init_repo(&neighbor);
        sync_managed_overlay(source.to_str().unwrap(), None, &selected, false)
            .await
            .unwrap();
        std::fs::write(source.join("preset.txt"), "two\n").unwrap();
        git(&source, &["commit", "-am", "update"]);
        std::fs::write(selected.join("untracked.txt"), "disposable\n").unwrap();
        std::fs::write(neighbor.join("untracked.txt"), "preserve\n").unwrap();
        let neighbor_head = head_short(&neighbor).await.unwrap();

        sync_managed_overlay(source.to_str().unwrap(), None, &selected, false)
            .await
            .unwrap();

        assert_eq!(read_text(selected.join("preset.txt")), "two\n");
        assert!(!selected.join("untracked.txt").exists());
        assert_eq!(read_text(neighbor.join("preset.txt")), "one\n");
        assert_eq!(read_text(neighbor.join("untracked.txt")), "preserve\n");
        assert_eq!(head_short(&neighbor).await.unwrap(), neighbor_head);
        assert!(!neighbor.join(".git/FETCH_HEAD").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn configured_targets_are_ordered_preset_then_overlay() {
        let dir = std::env::temp_dir().join("shine-pull-targets");
        let config =
            external_base_config(&dir).with_presets_overlay_dir_override(Some(dir.join("overlay")));
        assert_eq!(
            configured_targets(&config),
            vec![
                PullTarget {
                    label: "preset source",
                    path: dir.join("presets"),
                    root_only: false,
                },
                PullTarget {
                    label: "overlay source",
                    path: dir.join("overlay"),
                    root_only: false,
                },
            ]
        );
    }

    #[tokio::test]
    async fn implicit_source_requires_its_own_worktree_root() {
        let state = temp_dir("implicit-root");
        let mut config = external_base_config(&state);
        config.allow_missing_presets_root = true;
        let target = configured_targets(&config).pop().unwrap();
        assert_eq!(target.repository().await.unwrap(), None);
        init_repo(&target.path);
        let actual = target.repository().await.unwrap().unwrap();
        assert_eq!(
            actual.canonicalize().unwrap(),
            target.path.canonicalize().unwrap()
        );
        // A .git entry alone does not prove Git selected this directory.
        git(
            &target.path,
            &["config", "core.worktree", state.to_str().unwrap()],
        );
        assert_eq!(target.repository().await.unwrap(), None);
        std::fs::remove_dir_all(state).unwrap();
    }

    #[tokio::test]
    async fn manual_pull_rejects_an_inactive_mirror_before_fetch() {
        let state = temp_dir("detached-mirror");
        let selected = state.join("overlay/sub");
        init_repo(&selected);
        let config =
            Config::new_for_test(&state).with_presets_overlay_dir_override(Some(selected.clone()));
        let error = handle_pull(&config, false).await.unwrap_err();
        assert!(error.to_string().contains("read-only"), "{error:#}");
        assert!(!selected.join(".git/FETCH_HEAD").exists());
        std::fs::remove_dir_all(state).unwrap();
    }

    #[tokio::test]
    async fn non_git_directory_has_nothing_to_pull() {
        let root = temp_dir("non-git");
        std::fs::create_dir_all(root.join("presets")).unwrap();
        let config = external_base_config(&root);

        handle_pull(&config, false).await.unwrap();

        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn rejected_pull_preserves_checkout_and_reports_its_path() {
        let special = if cfg!(unix) {
            (
                "review\nFORGED\r\t\u{1b}中文",
                r"review\nFORGED\r\t\u{1b}中文",
            )
        } else {
            ("review中文", "review中文")
        };
        for (label, displayed) in [("plain-checkout", "plain-checkout"), special] {
            let root = temp_dir(label);
            let presets = root.join("presets");
            init_repo(&presets);
            let config = external_base_config(&root);

            let assert_rejected = async |reason: &str| {
                let head = std::fs::read(presets.join(".git/HEAD")).unwrap();
                let error = handle_pull(&config, false).await.unwrap_err().to_string();
                assert!(
                    error.contains(reason) && error.contains(displayed),
                    "{error:?}"
                );
                assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
                assert!(!error.contains("\nFORGED"), "{error:?}");
                assert_eq!(std::fs::read(presets.join(".git/HEAD")).unwrap(), head);
                assert_eq!(read_text(presets.join("preset.txt")), "one\n");
                assert!(!presets.join(".git/FETCH_HEAD").exists());
            };

            assert_rejected("has no upstream").await;
            let local = presets.join("local.txt");
            std::fs::write(&local, "keep\n").unwrap();
            assert_rejected("uncommitted changes").await;
            assert_eq!(read_text(&local), "keep\n");
            std::fs::remove_file(local).unwrap();
            git(&presets, &["checkout", "--detach"]);
            assert_rejected("detached HEAD").await;
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[tokio::test]
    async fn pulls_fast_forward_from_local_remote() {
        let root = temp_dir("fast-forward");
        let (_, seed, url) = seed_remote(&root);
        let presets = root.join("presets");
        git(&root, &["clone", &url, presets.to_str().unwrap()]);
        std::fs::write(seed.join("overlay.txt"), "two\n").unwrap();
        git(&seed, &["add", "overlay.txt"]);
        git(&seed, &["commit", "-m", "update"]);
        git(&seed, &["push"]);
        let config = external_base_config(&root);

        handle_pull(&config, false).await.unwrap();

        assert_eq!(read_text(presets.join("overlay.txt")), "two\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Create a bare remote with a single `overlay.txt` commit and return
    /// `(remote_path, seed_worktree, url)` for driving further commits.
    fn seed_remote(root: &Path) -> (PathBuf, PathBuf, String) {
        let remote = root.join("remote.git");
        let seed = root.join("seed");
        std::fs::create_dir_all(root).unwrap();
        git(root, &["init", "--bare", remote.to_str().unwrap()]);
        git(
            root,
            &["clone", remote.to_str().unwrap(), seed.to_str().unwrap()],
        );
        git(&seed, &["config", "user.name", "Shine Tests"]);
        git(&seed, &["config", "user.email", "shine@example.invalid"]);
        std::fs::write(seed.join("overlay.txt"), "one\n").unwrap();
        git(&seed, &["add", "overlay.txt"]);
        git(&seed, &["commit", "-m", "initial"]);
        git(&seed, &["push", "-u", "origin", "HEAD"]);
        let url = remote.to_string_lossy().into_owned();
        (remote, seed, url)
    }

    fn commit_count(dir: &Path) -> String {
        let output = StdCommand::new("git")
            .args(["rev-list", "--count", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn managed_overlay_clone_rejects_unrepresentable_path_without_alias_writes() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let root = temp_dir("clone-native-path");
        std::fs::create_dir_all(&root).unwrap();
        let parent = root.join(OsString::from_vec(b"state-\xff".to_vec()));
        if let Err(error) = std::fs::create_dir(&parent) {
            eprintln!("filesystem cannot create non-UTF-8 fixture: {error}");
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        let alias = root.join("state-\u{fffd}");
        std::fs::create_dir(&alias).unwrap();
        std::fs::write(alias.join("preserve.txt"), "untouched").unwrap();
        let remote = root.join("remote");
        init_repo(&remote);
        let destination = parent.join("overlay");

        let error = sync_managed_overlay(remote.to_str().unwrap(), None, &destination, false)
            .await
            .unwrap_err();

        let children: Vec<_> = std::fs::read_dir(&alias)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(children, vec![OsString::from("preserve.txt")], "{error:#}");
        assert!(error.to_string().contains("not valid UTF-8"), "{error:#}");
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0);
        assert_eq!(read_text(alias.join("preserve.txt")), "untouched");
        assert_eq!(read_text(remote.join("preset.txt")), "one\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_rejects_parent_repository_without_mutation() {
        let root = temp_dir("parent-boundary");
        let parent = root.join("project");
        let remote = root.join("remote");
        init_repo(&parent);
        init_repo(&remote);
        git(&parent, &["remote", "add", "origin", "unchanged-origin"]);
        let dir = parent.join("state/overlay");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(parent.join("preset.txt"), "user changes\n").unwrap();
        std::fs::write(dir.join("local.txt"), "preserve\n").unwrap();
        let before = head_short(&parent).await.unwrap();
        let error = sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("standalone Git checkout"));
        assert_eq!(head_short(&parent).await.unwrap(), before);
        assert_eq!(read_text(parent.join("preset.txt")), "user changes\n");
        assert_eq!(read_text(dir.join("local.txt")), "preserve\n");
        assert_eq!(
            git_output(&parent, &["remote", "get-url", "origin"])
                .await
                .unwrap()
                .stdout,
            b"unchanged-origin\n"
        );
        assert!(!parent.join(".git/FETCH_HEAD").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_ignores_inherited_repository_environment() {
        const CHILD: &str = "SHINE_TEST_OVERLAY_GIT_ENV";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            sync_managed_overlay(
                root.join("remote").to_str().unwrap(),
                None,
                &root.join("overlay"),
                false,
            )
            .await
            .unwrap();
            return;
        }
        let root = temp_dir("inherited-git");
        let remote = root.join("remote");
        let unrelated = root.join("unrelated");
        init_repo(&remote);
        init_repo(&unrelated);
        let dir = root.join("overlay");
        sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        let before = head_short(&unrelated).await.unwrap();
        std::fs::write(unrelated.join("preset.txt"), "unrelated user changes\n").unwrap();
        std::fs::write(remote.join("preset.txt"), "remote update\n").unwrap();
        git(&remote, &["commit", "-am", "update"]);
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git_pull::tests::managed_overlay_ignores_inherited_repository_environment",
            ])
            .env(CHILD, &root)
            .env("GIT_DIR", unrelated.join(".git"))
            .env("GIT_WORK_TREE", &unrelated)
            .env("GIT_INDEX_FILE", unrelated.join(".git/index"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.worktree")
            .env("GIT_CONFIG_VALUE_0", &unrelated)
            .status()
            .await
            .unwrap();
        assert!(status.success());
        assert_eq!(read_text(dir.join("preset.txt")), "remote update\n");
        assert_eq!(
            read_text(unrelated.join("preset.txt")),
            "unrelated user changes\n"
        );
        assert_eq!(head_short(&unrelated).await.unwrap(), before);
        assert!(!unrelated.join(".git/FETCH_HEAD").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn managed_overlay_rejects_linked_checkout_and_metadata() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("linked-checkout");
        let remote = root.join("remote");
        let user = root.join("user");
        init_repo(&remote);
        init_repo(&user);
        let dir = root.join("overlay");
        symlink(&user, &dir).unwrap();
        assert!(
            sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
                .await
                .is_err()
        );
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        symlink(user.join(".git"), dir.join(".git")).unwrap();
        assert!(
            sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
                .await
                .is_err()
        );
        std::fs::remove_file(dir.join(".git")).unwrap();
        std::fs::write(
            dir.join(".git"),
            format!("gitdir: {}\n", user.join(".git").display()),
        )
        .unwrap();
        assert!(
            sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
                .await
                .is_err()
        );
        assert_eq!(read_text(user.join("preset.txt")), "one\n");
        assert!(!user.join(".git/FETCH_HEAD").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    tokio::task_local! {
        pub(super) static AFTER_RESET: Box<dyn Fn() + Send + Sync>;
    }

    async fn interrupted_refresh(change: &str) {
        use std::fs;
        let root = temp_dir("refresh-swap");
        let remote = root.join("remote");
        init_repo(&remote);
        let url = remote.to_str().unwrap();
        let state = root.join("state");
        let dir = state.join("overlay");
        sync_managed_overlay(url, None, &dir, false).await.unwrap();
        let alias = root.join("view");
        let redirect = change.ends_with("-alias");
        let dir = if redirect {
            crate::test_support::link_directory(&state, &alias);
            alias.join("overlay")
        } else {
            dir
        };
        // Check the checkout separately by keeping the runtime at its physical path.
        let selected = if change == "runtime-alias" {
            &alias
        } else {
            &state
        };
        let config =
            Config::new_for_test(selected).with_presets_overlay_git(Some(url.into()), None);
        let settings = "schema_version=2\n";
        fs::write(state.join("config.toml"), settings).unwrap();
        let lock = state.join("app-lifecycle.lock");
        let other = root.join("replacement");
        let previous = root.join("previous");
        let swap = match change {
            "runtime-alias" | "checkout-alias" => {
                sync_managed_overlay(url, None, &other.join("overlay"), false)
                    .await
                    .unwrap();
                fs::write(other.join("config.toml"), settings).unwrap();
                alias.clone()
            }
            "runtime" => {
                sync_managed_overlay(url, None, &other.join("overlay"), false)
                    .await
                    .unwrap();
                fs::write(other.join("config.toml"), settings).unwrap();
                fs::remove_file(other.join("app-lifecycle.lock")).unwrap();
                state.clone()
            }
            "checkout" => {
                init_repo(&other);
                dir.clone()
            }
            "lock" => {
                fs::write(&other, "").unwrap();
                lock.clone()
            }
            _ => unreachable!(),
        };
        let marker = dir.join("keep");
        let checkpoint = {
            let marker = marker.clone();
            let runtime = swap == state;
            move || {
                if redirect {
                    crate::test_support::redirect_directory(&swap, &other);
                } else {
                    fs::rename(&swap, &previous).unwrap();
                    fs::rename(&other, &swap).unwrap();
                }
                if runtime {
                    // Keep the original lock valid to isolate directory identity.
                    fs::rename(previous.join("app-lifecycle.lock"), &lock).unwrap();
                }
                fs::write(&marker, "must survive clean").unwrap();
            }
        };
        let result = AFTER_RESET
            .scope(
                Box::new(checkpoint),
                sync_overlay_selection(url, None, &dir, false, Selection::Link(&config)),
            )
            .await;
        assert!(
            marker.is_file(),
            "{change}: cleaned replacement, {result:?}"
        );
        let error = format!("{:#}", result.unwrap_err());
        let reason = match change {
            "runtime" | "runtime-alias" => "runtime directory changed",
            "checkout" | "checkout-alias" => "managed overlay directory changed",
            _ => "lock changed",
        };
        assert!(error.contains(reason), "{change}: {error}");
        assert_eq!(read_text(state.join("config.toml")), settings);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_mirror_refresh_rechecks_redirected_paths_after_reset() {
        interrupted_refresh("runtime-alias").await;
        interrupted_refresh("checkout-alias").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f16_mirror_refresh_rechecks_runtime_after_reset() {
        interrupted_refresh("runtime").await;
    }

    #[tokio::test]
    async fn f16_mirror_refresh_rechecks_app_lock_after_reset() {
        interrupted_refresh("lock").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f16_mirror_refresh_rechecks_checkout_after_reset() {
        interrupted_refresh("checkout").await;
    }

    #[tokio::test]
    async fn managed_overlay_cleans_untracked_ignored_and_nested_overrides_only_after_fetch() {
        let root = temp_dir("stale-overrides");
        let remote = root.join("remote");
        init_repo(&remote);
        std::fs::write(remote.join(".gitignore"), "ignored/\n").unwrap();
        git(&remote, &["add", ".gitignore"]);
        git(&remote, &["commit", "-m", "ignore generated files"]);
        let dir = root.join("overlay");
        sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        std::fs::write(dir.join("shine.env.toml"), "STALE = 'active'\n").unwrap();
        std::fs::create_dir(dir.join("ignored")).unwrap();
        std::fs::write(dir.join("ignored/secret.txt"), "local\n").unwrap();
        init_repo(&dir.join("app/stale"));
        std::fs::write(dir.join("preset.txt"), "local edits\n").unwrap();
        let origin = git_output(&dir, &["remote", "get-url", "origin"])
            .await
            .unwrap()
            .stdout;
        assert!(
            sync_managed_overlay(root.join("missing").to_str().unwrap(), None, &dir, false)
                .await
                .is_err()
        );
        assert!(dir.join("shine.env.toml").exists());
        assert!(dir.join("ignored/secret.txt").exists());
        assert!(dir.join("app/stale/.git").exists());
        assert_eq!(read_text(dir.join("preset.txt")), "local edits\n");
        assert_eq!(
            git_output(&dir, &["remote", "get-url", "origin"])
                .await
                .unwrap()
                .stdout,
            origin
        );
        // Even an unchanged remote HEAD must remove stale effective inputs.
        sync_managed_overlay(remote.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        assert!(!dir.join("shine.env.toml").exists());
        assert!(!dir.join("ignored").exists());
        assert!(!dir.join("app").exists());
        assert_eq!(read_text(dir.join("preset.txt")), "one\n");
        assert_eq!(read_text(remote.join("preset.txt")), "one\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    async fn assert_origin(dir: &Path, expected: &Path) {
        let output = git_output(dir, &["remote", "get-url", "origin"])
            .await
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            format!("{}\n", expected.display()).as_bytes()
        );
    }

    #[tokio::test]
    async fn f15_waiting_pull_cannot_clean_a_deselected_checkout() {
        let root = temp_dir("waiting-pull");
        let remote = root.join("remote");
        init_repo(&remote);
        let dir = root.join("overlay");
        let url = remote.to_str().unwrap();
        sync_managed_overlay(url, None, &dir, false).await.unwrap();
        std::fs::write(dir.join("local"), "keep").unwrap();
        let mut config =
            Config::new_for_test(&root).with_presets_overlay_git(Some(url.into()), None);
        let path = config.global_config_path();
        std::fs::write(
            &path,
            format!("presets_overlay_git={}\n", toml::Value::String(url.into())),
        )
        .unwrap();
        config
            .config_inputs
            .push(crate::config::ConfigInput::capture(&path).await.unwrap());
        let held = crate::persist::RegistryWrite::acquire(&root, "app-lifecycle.lock")
            .await
            .unwrap();
        let pull = handle_pull(&config, false);
        tokio::pin!(pull);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(120), &mut pull)
                .await
                .is_err()
        );
        std::fs::write(&path, "presets_overlay_git='other'\n").unwrap();
        drop(held);
        assert!(pull.await.is_err());
        assert_eq!(read_text(dir.join("local")), "keep");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_relink_uses_new_source_and_remote_default() {
        let root = temp_dir("relink");
        let first = root.join("first");
        let second = root.join("second");
        init_repo(&first);
        init_repo(&second);
        git(&first, &["branch", "-M", "old-default"]);
        git(&second, &["branch", "-M", "new-default"]);
        std::fs::write(second.join("preset.txt"), "second source\n").unwrap();
        git(&second, &["commit", "-am", "second source"]);
        let dir = root.join("overlay");
        sync_managed_overlay(first.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        sync_managed_overlay(second.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        assert_eq!(read_text(dir.join("preset.txt")), "second source\n");
        assert_origin(&dir, &second).await;

        // A failed relink must retain both the last working content and origin.
        assert!(
            sync_managed_overlay(root.join("missing").to_str().unwrap(), None, &dir, false)
                .await
                .is_err()
        );
        assert_eq!(read_text(dir.join("preset.txt")), "second source\n");
        assert_origin(&dir, &second).await;

        // Explicit branch selection still overrides the remote's default.
        git(&second, &["checkout", "-b", "selected"]);
        std::fs::write(second.join("preset.txt"), "selected branch\n").unwrap();
        git(&second, &["commit", "-am", "selected branch"]);
        git(&second, &["checkout", "new-default"]);
        sync_managed_overlay(second.to_str().unwrap(), Some("selected"), &dir, false)
            .await
            .unwrap();
        assert_eq!(read_text(dir.join("preset.txt")), "selected branch\n");
        sync_managed_overlay(second.to_str().unwrap(), None, &dir, false)
            .await
            .unwrap();
        assert_eq!(read_text(dir.join("preset.txt")), "second source\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_clones_shallow_then_force_mirrors() {
        let root = temp_dir("managed-overlay");
        let (_remote, seed, url) = seed_remote(&root);
        let dir = root.join("overlay");

        // First sync clones --depth 1: content present, history is a single commit.
        sync_managed_overlay(&url, None, &dir, false).await.unwrap();
        assert_eq!(read_text(dir.join("overlay.txt")), "one\n");
        assert_eq!(commit_count(&dir), "1");

        // Fast-forward update on the remote is mirrored.
        std::fs::write(seed.join("overlay.txt"), "two\n").unwrap();
        git(&seed, &["add", "overlay.txt"]);
        git(&seed, &["commit", "-m", "update"]);
        git(&seed, &["push"]);
        sync_managed_overlay(&url, None, &dir, false).await.unwrap();
        assert_eq!(read_text(dir.join("overlay.txt")), "two\n");

        // Rewritten history (amend + force-push) still mirrors where a
        // fast-forward pull would fail.
        std::fs::write(seed.join("overlay.txt"), "three\n").unwrap();
        git(&seed, &["add", "overlay.txt"]);
        git(&seed, &["commit", "--amend", "-m", "rewritten"]);
        git(&seed, &["push", "--force"]);
        sync_managed_overlay(&url, None, &dir, false).await.unwrap();
        assert_eq!(read_text(dir.join("overlay.txt")), "three\n");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_fetch_failure_keeps_existing_checkout() {
        let root = temp_dir("managed-overlay-offline");
        let (remote, _seed, url) = seed_remote(&root);
        let dir = root.join("overlay");
        sync_managed_overlay(&url, None, &dir, false).await.unwrap();

        // Remote disappears → the next sync's fetch fails, but the existing
        // checkout is left untouched and still usable.
        std::fs::remove_dir_all(&remote).unwrap();
        let error = sync_managed_overlay(&url, None, &dir, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("fetch"));
        assert_eq!(read_text(dir.join("overlay.txt")), "one\n");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn managed_overlay_clone_rejects_a_replaced_stage_or_concurrent_destination() {
        let root = temp_dir("stage-replacement");
        let path = root.join("stage");
        let dest = root.join("overlay");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::create_dir(&dest).unwrap();
        let parent = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        let stage = parent.open_dir_nofollow("stage").unwrap();
        verify_clone_stage(&path, &stage).unwrap();
        #[cfg(unix)]
        {
            std::fs::rename(&path, root.join("original")).unwrap();
            std::fs::create_dir(&path).unwrap();
            assert!(verify_clone_stage(&path, &stage).is_err());
        }
        drop(stage);
        assert!(publish_clone(&parent, "stage", dest.file_name().unwrap()).is_err());
        assert!(dest.is_dir() && path.is_dir());
        drop(parent);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_first_clone_preserves_unowned_staging_directory() {
        let root = temp_dir("preserve-staging");
        let old = root.join("overlay.shine-clone-tmp");
        std::fs::create_dir_all(&old).unwrap();
        let sentinel = old.join("personal");
        std::fs::write(&sentinel, "keep").unwrap();
        let dir = root.join("overlay");
        let remote = root.join("remote");
        let url = remote.to_str().unwrap();
        assert!(sync_managed_overlay(url, None, &dir, false).await.is_err());
        assert_eq!(read_text(&sentinel), "keep");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        init_repo(&remote);
        sync_managed_overlay(url, None, &dir, false).await.unwrap();
        assert_eq!(read_text(dir.join("preset.txt")), "one\n");
        assert_eq!(read_text(sentinel), "keep");
        assert!(root.join("app-lifecycle.lock").is_file());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 4);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn managed_overlay_failed_clone_leaves_no_dir() {
        let root = temp_dir("managed-overlay-badurl");
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("overlay");
        let bogus = root.join("does-not-exist.git");

        let error = sync_managed_overlay(&bogus.to_string_lossy(), None, &dir, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("clone"));
        assert!(
            !dir.exists(),
            "a failed first clone must not leave a managed overlay dir"
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

        std::fs::remove_dir_all(root).unwrap();
    }
}
