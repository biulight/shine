mod templates;
use super::LauncherFormat;
pub(crate) use templates::uses_native_cmd_literal_path;
use templates::*;

use crate::runtime::{
    BunDependencyMode, FileKind, FileSystemHost, FileSystemObservationHost, LinkRuntime,
};
use anyhow::Result;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

const LINKABLE_SCRIPT_EXTENSIONS: &[&str] = &["sh", "bash", "zsh", "fish", "ps1"];

/// Script extensions runnable through the `bun` runtime launcher.
const BUN_SCRIPT_EXTENSIONS: &[&str] = &["ts", "js", "mts", "mjs"];

#[cfg(not(unix))]
const EXECUTABLE_EXTENSIONS: &[&str] = &["sh", "ps1"];

// Marker lines identifying a shine-managed launcher. Unix and PowerShell use `#`;
// cmd uses its native `REM` form. Ownership and current-ness detection accept both.
const SHIM_MANAGED_MARKER: &str = "# shine-managed";
const CMD_SHIM_MANAGED_MARKER: &str = "REM shine-managed";
const SHIM_TARGET_PREFIX: &str = "# shine-target: ";

/// Runtime used to invoke a linked command.
///
/// `Native` is the historical behavior: a Unix symlink or a Windows bash/PowerShell
/// shim pointing directly at the script. `Bun` wraps the script in a generated
/// launcher that runs `bun <script> "$@"` — a real regular file on Unix (not a
/// symlink) carrying the managed marker, and a Bun shim on Windows.
/// Whether an existing on-disk launcher/shim is a current, stale, or foreign file.
///
/// Shared by the Unix bun-launcher path and the Windows shim path. `NotManaged`
/// protects user files: it means the file lacks the managed marker (or points at a
/// different source), so it is treated as a conflict, never silently replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LauncherStatus {
    Current,
    Stale,
    NotManaged,
}

pub struct LinkReport {
    pub created: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub conflicts: Vec<LinkConflict>,
    pub overwritten: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkConflictKind {
    ExistingEntry,
    DuplicateName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkConflict {
    pub link_path: PathBuf,
    pub source: PathBuf,
    pub kind: LinkConflictKind,
}

pub struct UnlinkReport {
    pub removed: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

pub(crate) struct ManagedLauncherProbe {
    pub resources: Vec<PreparedLauncherResource>,
    pub conflicts: Vec<PathBuf>,
}

#[derive(Clone)]
pub struct LinkSpec {
    pub format: LauncherFormat,
    pub source: PathBuf,
    pub link_name: OsString,
    pub runtime: LinkRuntime,
    /// Whether Bun may resolve locked third-party dependencies for this entry.
    pub bun_dependencies: BunDependencyMode,
    /// For `LinkRuntime::Bun`: ordered `--with` argument tokens (`KEY` or
    /// `SOURCE=TARGET`) injected at launch through `shine env run`. When empty,
    /// the launcher invokes Bun directly without a `shine env run` dependency.
    pub env: Vec<String>,
    /// Canonical installed target to lazily render before execution in external live mode.
    pub render_target: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedLauncherResource {
    Symlink {
        destination: PathBuf,
        target: PathBuf,
    },
    File {
        destination: PathBuf,
        bytes: Vec<u8>,
        unix_mode: Option<u32>,
    },
}

impl PreparedLauncherResource {
    pub(crate) fn destination(&self) -> &Path {
        match self {
            Self::Symlink { destination, .. } | Self::File { destination, .. } => destination,
        }
    }
}

pub(crate) fn prepare_launcher_resources(
    bin_dir: &Path,
    spec: &LinkSpec,
) -> Vec<PreparedLauncherResource> {
    let link_path = command_path_for_name(bin_dir, &spec.link_name);
    let (binding, live_bun) = match &spec.format {
        LauncherFormat::WindowsUtf8Bun { config_dir } if spec.render_target.is_none() => {
            (Some(config_dir.as_path()), None)
        }
        LauncherFormat::RuntimeBoundV1 { config_dir } => (Some(config_dir.as_path()), None),
        LauncherFormat::LiveBunV2 { config_dir }
        | LauncherFormat::LiveBunV3 { config_dir }
        | LauncherFormat::WindowsUtf8Bun { config_dir } => (
            None,
            spec.render_target
                .as_deref()
                .map(|target| (config_dir, target)),
        ),
        LauncherFormat::Legacy | LauncherFormat::NativeCmdV2 => (None, None),
    };
    #[cfg(unix)]
    {
        let content = if let Some((config, target)) = live_bun {
            Some(unix_live_bun_launch_content(&spec.source, config, target))
        } else if let Some(target) = spec.render_target.as_deref() {
            Some(unix_live_launcher_content(
                &spec.source,
                &launcher_command_name(&link_path),
                spec.runtime,
                spec.bun_dependencies,
                &spec.env,
                target,
                binding,
            ))
        } else if spec.runtime == LinkRuntime::Bun {
            Some(unix_bun_launcher_content(
                &spec.source,
                &launcher_command_name(&link_path),
                spec.bun_dependencies,
                &spec.env,
                binding,
            ))
        } else {
            None
        };
        match content {
            Some(content) => vec![PreparedLauncherResource::File {
                destination: link_path,
                bytes: content.into_bytes(),
                unix_mode: Some(0o755),
            }],
            None => vec![PreparedLauncherResource::Symlink {
                destination: link_path,
                target: spec.source.clone(),
            }],
        }
    }
    #[cfg(not(unix))]
    {
        let name = launcher_command_name(&link_path);
        let ps1 = if let Some((config, target)) = live_bun {
            powershell_live_bun_launch_content(
                &spec.source,
                config,
                target,
                !matches!(spec.format, LauncherFormat::LiveBunV2 { .. }),
            )
        } else {
            powershell_shim_content(
                &spec.source,
                spec.runtime,
                &name,
                spec.bun_dependencies,
                &spec.env,
                spec.render_target.as_deref(),
                binding,
            )
        };
        let cmd = if let LauncherFormat::WindowsUtf8Bun { config_dir } = &spec.format {
            cmd_utf8_bun_content(spec, config_dir)
        } else if let Some((config, target)) = live_bun {
            cmd_live_bun_launch_content(&spec.source, config, target)
        } else {
            let content = cmd_shim_content(
                &spec.source,
                spec.runtime,
                &name,
                spec.bun_dependencies,
                &spec.env,
                spec.render_target.as_deref(),
                binding,
            );
            if spec.format == LauncherFormat::NativeCmdV2 {
                correct_native_cmd_path(content, &spec.source)
            } else {
                content
            }
        };
        vec![
            PreparedLauncherResource::File {
                destination: link_path.clone(),
                bytes: ps1.into_bytes(),
                unix_mode: None,
            },
            PreparedLauncherResource::File {
                destination: link_path.with_extension("cmd"),
                bytes: cmd.into_bytes(),
                unix_mode: None,
            },
        ]
    }
}

pub(crate) async fn apply_prepared_launcher_resource(
    host: &impl FileSystemHost,
    resource: &PreparedLauncherResource,
) -> Result<()> {
    let destination = resource.destination();
    if let Some(parent) = destination.parent() {
        host.create_dir_all(parent)
            .await
            .map_err(|error| error.into_anyhow("creating shell launcher directory"))?;
    }
    match resource {
        PreparedLauncherResource::Symlink {
            destination,
            target,
        } => host
            .symlink(target, destination)
            .await
            .map_err(|error| error.into_anyhow("creating shell symlink")),
        PreparedLauncherResource::File {
            destination,
            bytes,
            unix_mode,
        } => {
            host.write_atomic(destination, bytes)
                .await
                .map_err(|error| error.into_anyhow("writing shell launcher"))?;
            if let Some(mode) = unix_mode {
                host.set_mode(destination, *mode)
                    .await
                    .map_err(|error| error.into_anyhow("setting shell launcher permissions"))?;
            }
            Ok(())
        }
    }
}

pub(crate) async fn prepared_launcher_resource_is_exact(
    host: &impl FileSystemObservationHost,
    resource: &PreparedLauncherResource,
) -> Result<bool> {
    let metadata = match host.metadata(resource.destination()).await {
        Ok(metadata) => metadata,
        Err(error) if error.is_not_found() => return Ok(false),
        Err(error) => return Err(error.into_anyhow("observing prepared Shell launcher")),
    };
    Ok(match resource {
        PreparedLauncherResource::Symlink { target, .. } => {
            metadata.kind == FileKind::Symlink
                && host
                    .read_link(resource.destination())
                    .await
                    .is_ok_and(|current| current == *target)
        }
        PreparedLauncherResource::File {
            bytes, unix_mode, ..
        } => {
            metadata.kind == FileKind::File
                && host
                    .read(resource.destination())
                    .await
                    .is_ok_and(|current| current == *bytes)
                && unix_mode.is_none_or(|expected| {
                    metadata
                        .unix_mode
                        .is_some_and(|mode| mode & 0o777 == expected)
                })
        }
    })
}

async fn host_remove_link(host: &impl FileSystemHost, link_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        host.remove_file(link_path)
            .await
            .map_err(|error| error.into_anyhow("removing existing shell launcher"))
    }
    #[cfg(not(unix))]
    {
        for path in [link_path.to_path_buf(), link_path.with_extension("cmd")] {
            match host.remove_file(&path).await {
                Ok(()) => {}
                Err(error) if error.is_not_found() => {}
                Err(error) => {
                    return Err(error.into_anyhow("removing existing shell shim"));
                }
            }
        }
        Ok(())
    }
}

async fn host_create_link(
    host: &impl FileSystemHost,
    bin_dir: &Path,
    spec: &LinkSpec,
) -> Result<()> {
    for resource in prepare_launcher_resources(bin_dir, spec) {
        apply_prepared_launcher_resource(host, &resource).await?;
    }
    Ok(())
}

async fn host_launcher_status(
    host: &impl FileSystemObservationHost,
    bin_dir: &Path,
    link_path: &Path,
    spec: &LinkSpec,
) -> Result<LauncherStatus> {
    let source = &spec.source;
    let content = match host.read(link_path).await {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(_) => return Ok(LauncherStatus::NotManaged),
        },
        Err(_) => return Ok(LauncherStatus::NotManaged),
    };
    if !has_shim_managed_marker(&content) {
        return Ok(LauncherStatus::NotManaged);
    }
    let Some(target) = shim_target_from_content(&content) else {
        return Ok(LauncherStatus::Stale);
    };
    #[cfg(unix)]
    if target.as_os_str() != source.as_os_str() {
        return Ok(LauncherStatus::NotManaged);
    }
    #[cfg(not(unix))]
    if windows_path_key(&target) != windows_path_key(source) {
        return Ok(LauncherStatus::NotManaged);
    }

    for resource in prepare_launcher_resources(bin_dir, spec) {
        // Legacy byte checks ignore the mode of the file we already read.
        if spec.format.config_dir().is_none()
            && let PreparedLauncherResource::File {
                destination, bytes, ..
            } = &resource
            && destination == link_path
        {
            if content.as_bytes() != bytes {
                return Ok(LauncherStatus::Stale);
            }
        } else if !prepared_launcher_resource_is_exact(host, &resource).await? {
            return Ok(LauncherStatus::Stale);
        }
    }
    Ok(LauncherStatus::Current)
}

async fn host_source_is_linkable(_host: &impl FileSystemHost, path: &Path) -> bool {
    if has_linkable_script_extension(path) {
        return true;
    }
    #[cfg(unix)]
    return _host
        .metadata(path)
        .await
        .ok()
        .and_then(|metadata| metadata.unix_mode)
        .is_some_and(|mode| mode & 0o111 != 0);
    #[cfg(not(unix))]
    return path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXECUTABLE_EXTENSIONS.contains(&extension));
}

pub async fn link_executables_with_host(
    host: &impl FileSystemHost,
    bin_dir: &Path,
    specs: &[LinkSpec],
    overwrite: bool,
) -> Result<LinkReport> {
    let mut report = LinkReport {
        created: Vec::new(),
        skipped: Vec::new(),
        conflicts: Vec::new(),
        overwritten: Vec::new(),
    };
    let mut seen = HashSet::new();
    for spec in specs {
        if spec.runtime == LinkRuntime::Native && !host_source_is_linkable(host, &spec.source).await
        {
            continue;
        }
        if spec.source.file_name().is_none() {
            continue;
        }
        if !seen.insert(spec.link_name.clone()) {
            report.conflicts.push(LinkConflict {
                link_path: command_path_for_name(bin_dir, &spec.link_name),
                source: spec.source.clone(),
                kind: LinkConflictKind::DuplicateName,
            });
            continue;
        }
        let link_path = command_path_for_name(bin_dir, &spec.link_name);
        match host.metadata(&link_path).await {
            Ok(metadata) if metadata.kind == FileKind::Symlink => {
                let current = host
                    .read_link(&link_path)
                    .await
                    .is_ok_and(|target| target == spec.source && spec.render_target.is_none());
                if current {
                    report.skipped.push(link_path);
                } else if overwrite {
                    host_remove_link(host, &link_path).await?;
                    host_create_link(host, bin_dir, spec).await?;
                    report.overwritten.push(link_path);
                } else {
                    report.conflicts.push(LinkConflict {
                        link_path,
                        source: spec.source.clone(),
                        kind: LinkConflictKind::ExistingEntry,
                    });
                }
            }
            Ok(_) => match host_launcher_status(host, bin_dir, &link_path, spec).await? {
                LauncherStatus::Current => report.skipped.push(link_path),
                LauncherStatus::Stale => {
                    host_remove_link(host, &link_path).await?;
                    host_create_link(host, bin_dir, spec).await?;
                    report.overwritten.push(link_path);
                }
                LauncherStatus::NotManaged if overwrite => {
                    host_remove_link(host, &link_path).await?;
                    host_create_link(host, bin_dir, spec).await?;
                    report.overwritten.push(link_path);
                }
                LauncherStatus::NotManaged => report.conflicts.push(LinkConflict {
                    link_path,
                    source: spec.source.clone(),
                    kind: LinkConflictKind::ExistingEntry,
                }),
            },
            Err(error) if error.is_not_found() => {
                host_create_link(host, bin_dir, spec).await?;
                report.created.push(link_path);
            }
            Err(error) => return Err(error.into_anyhow("inspecting shell launcher")),
        }
    }
    Ok(report)
}

pub async fn unlink_managed_command_with_host(
    host: &impl FileSystemHost,
    bin_dir: &Path,
    command: &OsStr,
    managed_roots: &[PathBuf],
    dry_run: bool,
) -> Result<UnlinkReport> {
    let probe = probe_managed_command_with_host(host, bin_dir, command, managed_roots).await?;
    if !probe.conflicts.is_empty() {
        return Ok(UnlinkReport {
            removed: Vec::new(),
            skipped: probe.conflicts,
        });
    }
    let removed = probe
        .resources
        .iter()
        .map(|resource| resource.destination().to_path_buf())
        .collect::<Vec<_>>();
    if !dry_run {
        for path in &removed {
            host.remove_file(path)
                .await
                .map_err(|error| error.into_anyhow("removing managed shell launcher"))?;
        }
    }
    Ok(UnlinkReport {
        removed,
        skipped: Vec::new(),
    })
}

pub(crate) async fn probe_managed_command_with_host(
    host: &impl FileSystemObservationHost,
    bin_dir: &Path,
    command: &OsStr,
    managed_roots: &[PathBuf],
) -> Result<ManagedLauncherProbe> {
    let mut probe = probe_launcher_parts(
        host,
        bin_dir,
        command,
        LauncherCheck::Ownership(managed_roots),
    )
    .await?;
    if !probe.conflicts.is_empty() {
        probe.resources.clear();
    }
    Ok(probe)
}

// Keep ownership separate from the broader dependency veto. A concrete
// check also lets the observation future cross the batch verification port.
enum LauncherCheck<'a> {
    Ownership(&'a [PathBuf]),
    Dependency {
        root: &'a Path,
        sources: &'a mut HashSet<PathBuf>,
    },
}

// A conflicting companion prevents claiming a launcher, but cannot erase
// evidence that another part still depends on a shared snapshot.
async fn probe_launcher_parts(
    host: &impl FileSystemObservationHost,
    bin_dir: &Path,
    command: &OsStr,
    mut check: LauncherCheck<'_>,
) -> Result<ManagedLauncherProbe> {
    let primary = command_path_for_name(bin_dir, command);
    #[cfg(unix)]
    let candidates = vec![primary];
    #[cfg(not(unix))]
    let candidates = vec![primary.clone(), primary.with_extension("cmd")];

    let mut resources = Vec::new();
    let mut conflicts = Vec::new();
    for path in candidates {
        let metadata = match host.metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error.into_anyhow("inspecting shell launcher")),
        };
        let (target, resource) = if metadata.kind == FileKind::Symlink {
            let target = host
                .read_link(&path)
                .await
                .map_err(|error| error.into_anyhow("reading shell launcher target"))?;
            (
                target.clone(),
                PreparedLauncherResource::Symlink {
                    destination: path.clone(),
                    target,
                },
            )
        } else if metadata.kind == FileKind::File {
            let bytes = host
                .read(&path)
                .await
                .map_err(|error| error.into_anyhow("reading shell launcher"))?;
            let target = String::from_utf8(bytes.clone())
                .ok()
                .filter(|content| has_shim_managed_marker(content))
                .and_then(|content| shim_target_from_content(&content));
            let Some(target) = target else {
                conflicts.push(path);
                continue;
            };
            (
                target,
                PreparedLauncherResource::File {
                    destination: path.clone(),
                    bytes,
                    // Windows companions have no Unix mode in the receipt.
                    // A synthetic host can still report one.
                    unix_mode: metadata
                        .unix_mode
                        .filter(|_| cfg!(unix))
                        .map(|mode| mode & 0o777),
                },
            )
        } else {
            conflicts.push(path);
            continue;
        };
        let matches = match &mut check {
            LauncherCheck::Ownership(roots) => roots
                .iter()
                .any(|root| target_is_managed(&target, root, bin_dir)),
            LauncherCheck::Dependency { root, sources } => {
                use super::file_claims::directory_identity;
                // Resolve aliases before walking up. Keep original paths for ownership.
                let root = directory_identity(host, root).await?;
                let path = directory_identity(host, &bin_dir.join(&target)).await?;
                if let Some(source) = managed_relative_target(&path, &root, bin_dir) {
                    sources.insert(source);
                    true
                } else {
                    false
                }
            }
        };
        if matches {
            resources.push(resource);
        } else {
            conflicts.push(path);
        }
    }
    Ok(ManagedLauncherProbe {
        resources,
        conflicts,
    })
}

pub fn command_path_for_name(bin_dir: &Path, stem: &OsStr) -> PathBuf {
    #[cfg(unix)]
    {
        bin_dir.join(stem)
    }
    #[cfg(not(unix))]
    {
        let mut name = stem.to_os_string();
        name.push(".ps1");
        bin_dir.join(name)
    }
}

pub fn link_stem(path: &Path) -> std::ffi::OsString {
    if has_linkable_script_extension(path) || has_bun_script_extension(path) {
        path.file_stem().map(|s| s.to_owned()).unwrap_or_default()
    } else {
        path.file_name().map(|n| n.to_owned()).unwrap_or_default()
    }
}

fn has_linkable_script_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| LINKABLE_SCRIPT_EXTENSIONS.contains(&ext))
        .unwrap_or(false)
}

fn has_bun_script_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| BUN_SCRIPT_EXTENSIONS.contains(&ext))
        .unwrap_or(false)
}

/// True when `target` (from a launcher's native target marker or a symlink) lexically
/// resolves under `managed_root`. Relative targets are resolved against `bin_dir`.
/// Works even if the target file no longer exists.
fn target_is_managed(target: &Path, managed_root: &Path, bin_dir: &Path) -> bool {
    managed_relative_target(target, managed_root, bin_dir).is_some()
}

fn managed_relative_target(target: &Path, managed_root: &Path, bin_dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    let (target, managed_root, bin_dir) = {
        // Windows shim markers use the native spelling without the verbatim
        // prefix. Compare the root in that same spelling, retaining component
        // boundaries and refusing a lossy path conversion.
        let native = |path: &Path| {
            path.to_str()
                .map(super::path_text::strip_windows_verbatim_prefix)
                .map(PathBuf::from)
        };
        (native(target)?, native(managed_root)?, native(bin_dir)?)
    };
    bin_dir
        .join(target)
        .strip_prefix(managed_root)
        .ok()
        .map(Path::to_path_buf)
}

// An installed launcher can outlive both its receipt and its catalog entry.
// Inspect one bin level once per planning or publication boundary. Either
// Windows companion can veto a write. Neither authorizes a mutation.
#[derive(Default)]
pub(super) struct UnrecordedLaunchers(Option<Vec<(OsString, PathBuf)>>);

impl UnrecordedLaunchers {
    pub(super) async fn consumes(
        &mut self,
        host: &impl FileSystemObservationHost,
        bin: &Path,
        manifest: &super::ShellManifest,
        output: &Path,
        selected: Option<&super::ShellCategory>,
    ) -> Result<bool> {
        use super::file_claims::directory_identity;
        use crate::install::manifest::claim_key;
        if self.0.is_none() {
            let mut targets = Vec::new();
            let paths = match host.read_dir(bin).await {
                Ok(paths) => paths,
                Err(e) if e.is_not_found() => Vec::new(),
                Err(e) => return Err(e.into_anyhow("checking installed Shell launchers")),
            };
            let recorded = manifest
                .entries
                .iter()
                .map(|e| claim_key(Path::new(&e.command)))
                .collect::<HashSet<_>>();
            for path in paths {
                #[cfg(windows)]
                if !path.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case(OsStr::new("cmd"))
                        || e.eq_ignore_ascii_case(OsStr::new("ps1"))
                }) {
                    continue;
                }
                let Some(name) = (if cfg!(windows) {
                    path.file_stem()
                } else {
                    path.file_name()
                }) else {
                    continue;
                };
                if recorded.contains(&claim_key(Path::new(name))) {
                    continue;
                }
                let meta = match host.metadata(&path).await {
                    Ok(m) => m,
                    // Sockets, FIFOs and devices cannot be managed launchers.
                    Err(e) if e.is_not_found() || e.is_unsupported() => continue,
                    Err(e) => return Err(e.into_anyhow("inspecting unrecorded launcher")),
                };
                let target = match meta.kind {
                    FileKind::Directory => continue,
                    FileKind::Symlink => host
                        .read_link(&path)
                        .await
                        .map_err(|e| e.into_anyhow("reading unrecorded link"))?,
                    FileKind::File => {
                        let bytes = host
                            .launcher_header(&path)
                            .await
                            .map_err(|e| e.into_anyhow("reading unrecorded launcher"))?;
                        let text = String::from_utf8_lossy(&bytes);
                        let Some(target) = shim_target_from_content(&text)
                            .filter(|_| has_shim_managed_marker(&text))
                        else {
                            continue;
                        };
                        target
                    }
                };
                targets.push((name.to_owned(), bin.join(target)));
            }
            self.0 = Some(targets);
        }
        let Some(targets) = self.0.as_ref().filter(|v| !v.is_empty()) else {
            return Ok(false);
        };
        let destination = claim_key(&directory_identity(host, output).await?);
        for (name, target) in targets {
            if selected.is_some_and(|c| c.files.iter().any(|f| OsStr::new(&f.command_name) == name))
            {
                continue;
            }
            if claim_key(&directory_identity(host, target).await?) == destination {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub(super) enum SnapshotDependency {
    Source(PathBuf),
    Ambiguous,
}

// A dependency can veto tree changes but never authorizes launcher writes.
// Resolve relative links for this check only, retaining stricter ownership rules.
pub(super) async fn snapshot_dependency(
    host: &impl FileSystemObservationHost,
    bin: &Path,
    command: &OsStr,
    root: &Path,
) -> Result<Option<SnapshotDependency>> {
    let mut sources = HashSet::new();
    let parts = probe_launcher_parts(
        host,
        bin,
        command,
        LauncherCheck::Dependency {
            root,
            sources: &mut sources,
        },
    )
    .await?;
    if parts.resources.is_empty() {
        return Ok(None);
    }
    if parts.conflicts.is_empty()
        && sources.len() == 1
        && (!cfg!(windows) || parts.resources.len() == 2)
        && let Some(source) = sources.into_iter().next()
    {
        Ok(Some(SnapshotDependency::Source(source)))
    } else {
        Ok(Some(SnapshotDependency::Ambiguous))
    }
}

fn has_shim_managed_marker(content: &str) -> bool {
    content.contains(SHIM_MANAGED_MARKER) || content.contains(CMD_SHIM_MANAGED_MARKER)
}

/// The command name a launcher exposes — the link path's file stem.
fn launcher_command_name(link_path: &Path) -> String {
    link_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn shim_target_from_content(content: &str) -> Option<PathBuf> {
    content.lines().find_map(|line| {
        line.strip_prefix(SHIM_TARGET_PREFIX)
            .or_else(|| line.strip_prefix("REM shine-target: "))
            .map(PathBuf::from)
    })
}

#[cfg(test)]
mod tests;
