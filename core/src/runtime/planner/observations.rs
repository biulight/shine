//! Observations.

use super::*;

pub(super) fn add_sys_bootstrap_install_permissions<H>(
    runtime: &CoreRuntime<H>,
    os_id: &str,
    item: &SysItem,
    install: &SysInstall,
    permissions: &mut PermissionAccumulator,
    shared_permissions: &mut PermissionAccumulator,
) -> Result<()> {
    match install {
        SysInstall::Package { provider, .. } => {
            let program = match provider {
                SysPackageProvider::Homebrew | SysPackageProvider::HomebrewCask => "brew",
                SysPackageProvider::Apt => "apt-get",
                SysPackageProvider::Pacman => "pacman",
                SysPackageProvider::Winget => "winget",
            };
            permissions.implicit(PermissionV1::Command {
                program: program.to_string(),
            });
            permissions.implicit(PermissionV1::Network {
                scope: NetworkScopeV1::Any,
            });
        }
        SysInstall::Script { path, .. } => {
            permissions.require(PermissionV1::Filesystem {
                access: FilesystemAccessV1::Execute,
                path: format!("preset:{}", path.replace('\\', "/")),
            });
            permissions.implicit(PermissionV1::Command {
                program: match os_id {
                    "windows" => "powershell.exe",
                    "macos" => "zsh",
                    _ => "bash",
                }
                .to_string(),
            });
            add_shine_write_permission(
                runtime.context(),
                shared_permissions,
                &runtime.context().shine_dir.join("runtime/sys").join(os_id),
                FilesystemPurposeV1::Maintenance,
                "sys/bootstrap",
            );
            shared_permissions.implicit_for(
                PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Remove,
                    path: review_path(
                        runtime.context(),
                        &runtime.context().shine_dir.join("runtime/sys").join(os_id),
                    ),
                },
                FilesystemPurposeV1::Maintenance,
                "sys/bootstrap",
            );
        }
    }
    if crate::runtime::sys_bootstrap::sys_install_requires_admin(os_id, install, item)? {
        permissions.implicit(PermissionV1::Administrator);
    }
    for name in runtime.context().proxy_env.keys() {
        permissions.implicit(PermissionV1::Environment {
            name: name.clone(),
            sensitivity: EnvironmentSensitivityV1::Plain,
        });
    }
    Ok(())
}

pub(super) fn validate_app_request(request: &AppPlanRequest) -> Result<()> {
    if !request.adopt_json_keys.is_empty() && request.operation != LifecycleOperation::Upgrade {
        bail!("JSON key adoption requires an App upgrade");
    }
    if request.purge && request.operation != LifecycleOperation::Uninstall {
        bail!("App purge is valid only for uninstall Plans");
    }
    if request.prune_stale && request.operation != LifecycleOperation::Upgrade {
        bail!("App stale pruning is valid only for upgrade Plans");
    }
    if request.force
        && !matches!(
            request.operation,
            LifecycleOperation::Install | LifecycleOperation::Uninstall
        )
    {
        bail!("App force is valid only for install or uninstall Plans");
    }
    Ok(())
}

pub(super) fn validate_shell_request(request: &ShellPlanRequest) -> Result<()> {
    if request.purge && request.operation != LifecycleOperation::Uninstall {
        bail!("Shell purge is valid only for uninstall Plans");
    }
    if request.force && request.operation != LifecycleOperation::Install {
        bail!("Shell force is valid only for install Plans");
    }
    Ok(())
}

pub(super) fn capture_context(
    state: &mut StateCapture,
    context: &crate::runtime::RuntimeContext,
) -> Result<()> {
    state.public("platform", context.platform.as_str())?;
    if let crate::runtime::OverlaySource::Managed(identity) = context.overlay_source {
        state.public("managed-overlay-source", identity.as_hex())?;
    }
    if let Some(roots) = &context.development_roots {
        for (kind, root) in roots {
            state.public(
                format!("development-root:{kind:?}"),
                sha256_hex(root.as_os_str().as_encoded_bytes()),
            )?;
        }
    }
    state.public("external-presets", context.is_external_presets.to_string())?;
    state.public(
        "external-shell-mode",
        match context.external_shell_mode {
            ExternalShellMode::Snapshot => "snapshot",
            ExternalShellMode::Live => "live",
        },
    )?;
    state.public(
        "home",
        sha256_hex(context.home_dir.as_os_str().as_encoded_bytes()),
    )?;
    state.public(
        "shine",
        sha256_hex(context.shine_dir.as_os_str().as_encoded_bytes()),
    )?;
    state.public(
        "trust-grants",
        sha256_hex(&serde_json::to_vec(&context.trust_grants)?),
    )?;
    Ok(())
}

pub(super) fn capture_request_mode(
    state: &mut StateCapture,
    target: Option<&str>,
    force: bool,
    purge: bool,
    prune_stale: bool,
) -> Result<()> {
    state.public("target", target.unwrap_or("all"))?;
    state.public("force", force.to_string())?;
    state.public("purge", purge.to_string())?;
    state.public("prune-stale", prune_stale.to_string())?;
    Ok(())
}

pub(super) fn capture_manifest_selection<T: serde::Serialize>(
    state: &mut StateCapture,
    label: &str,
    present: bool,
    schema_version: u32,
    entries: &T,
) -> Result<()> {
    state.public(format!("{label}:present"), present.to_string())?;
    state.public(format!("{label}:schema"), schema_version.to_string())?;
    let encoded = serde_json::to_vec(entries)?;
    state.bytes(format!("{label}:entries"), Some(&encoded))
}

pub(super) fn path_observation(kind: FileKind, mode: Option<u32>, fingerprint: &str) -> String {
    format!("{kind:?}:{}:{fingerprint}", mode.unwrap_or_default())
}

pub(super) async fn capture_path_state(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    label: String,
    path: &Path,
) -> Result<Option<FileKind>> {
    capture_path_state_checked(host, state, label, path, |_| Ok(()))
        .await
        .map(|meta| meta.map(|m| m.kind))
}

pub(super) async fn capture_path_state_checked(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    label: String,
    path: &Path,
    check: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<Option<crate::runtime::FileMetadata>> {
    match host.metadata(path).await {
        Ok(metadata) => {
            let fingerprint = match metadata.kind {
                FileKind::File => match read_optional(host, path).await? {
                    Some(bytes) => {
                        check(&bytes)?;
                        sha256_hex(&bytes)
                    }
                    None => "none".to_string(),
                },
                FileKind::Symlink => host
                    .read_link(path)
                    .await
                    .map(|target| sha256_hex(target.as_os_str().as_encoded_bytes()))
                    .unwrap_or_else(|_| "unreadable".to_string()),
                FileKind::Directory => "none".to_string(),
            };
            let value = path_observation(metadata.kind, metadata.unix_mode, &fingerprint);
            state.public(label, value)?;
            Ok(Some(metadata))
        }
        Err(error) if error.is_not_found() => {
            state.public(label, "missing")?;
            Ok(None)
        }
        Err(error) => Err(error.into_anyhow("observing planned resource")),
    }
}

pub(super) async fn capture_tree_state(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    label: String,
    root: &Path,
) -> Result<()> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let resource = if relative.as_os_str().is_empty() {
            "root".to_string()
        } else {
            logical_path(relative)
        };
        capture_path_state(host, state, format!("{label}:{resource}"), &path).await?;
        match host.metadata(&path).await {
            Ok(metadata) if metadata.kind == FileKind::Directory => {
                let mut children = host
                    .read_dir(&path)
                    .await
                    .map_err(|error| error.into_anyhow("observing planned resource tree"))?;
                children.sort();
                pending.extend(children.into_iter().rev());
            }
            Ok(_) => {}
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(error.into_anyhow("observing planned resource tree")),
        }
    }
    Ok(())
}

pub(super) async fn path_exists(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<bool> {
    match host.metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error.into_anyhow("observing planned resource")),
    }
}

pub(in crate::runtime) async fn shell_snapshot_tree_current(
    host: &impl FileSystemObservationHost,
    root: &Path,
    expected: &BTreeMap<PathBuf, (u64, bool)>,
) -> Result<bool> {
    let metadata = match host.metadata(root).await {
        Ok(metadata) => metadata,
        Err(error) if error.is_not_found() => return Ok(false),
        Err(error) => return Err(error.into_anyhow("observing planned Shell snapshot")),
    };
    if metadata.kind != FileKind::Directory {
        return Ok(false);
    }
    let mut actual = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let mut children = host
            .read_dir(&directory)
            .await
            .map_err(|error| error.into_anyhow("observing planned Shell snapshot tree"))?;
        children.sort();
        for path in children {
            let metadata = host
                .metadata(&path)
                .await
                .map_err(|error| error.into_anyhow("observing planned Shell snapshot entry"))?;
            match metadata.kind {
                FileKind::Directory => pending.push(path),
                FileKind::File => {
                    let bytes = host.read(&path).await.map_err(|error| {
                        error.into_anyhow("reading planned Shell snapshot entry")
                    })?;
                    actual.insert(
                        path.strip_prefix(root)
                            .context("planned Shell snapshot escaped its root")?
                            .to_path_buf(),
                        (
                            crate::install::hash_content(&bytes),
                            cfg!(unix) && metadata.unix_mode.is_some_and(|mode| mode & 0o111 != 0),
                        ),
                    );
                }
                FileKind::Symlink => return Ok(false),
            }
        }
    }
    Ok(actual == *expected)
}

pub(super) async fn read_optional(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<Option<Vec<u8>>> {
    match host.read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error.into_anyhow("reading planned state")),
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn planned_app_manifest(&self) -> Result<(AppManifest, Option<Vec<u8>>)> {
        load_app_manifest(self.host(), &self.context().shine_dir)
            .await
            .map_err(crate::runtime::inspection::manifest_diagnostic("app"))
    }

    pub(super) async fn planned_sys_manifest(&self) -> Result<(SysRunManifest, Option<Vec<u8>>)> {
        load_sys_manifest(self.host(), &self.context().shine_dir)
            .await
            .map_err(crate::runtime::inspection::manifest_diagnostic("sys"))
    }
}

async fn load_app_manifest(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(AppManifest, Option<Vec<u8>>)> {
    let bytes = read_optional(host, &shine_dir.join("app-manifest.toml")).await?;
    let mut manifest: AppManifest = bytes
        .as_deref()
        .map(toml::from_slice)
        .transpose()?
        .unwrap_or_default();
    manifest.normalize_schema_version()?;
    Ok((manifest, bytes))
}

pub(super) async fn load_shell_manifest(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(ShellManifest, Option<Vec<u8>>)> {
    let bytes = read_optional(host, &shine_dir.join("shell-manifest.toml")).await?;
    let mut manifest: ShellManifest = bytes
        .as_deref()
        .map(toml::from_slice)
        .transpose()?
        .unwrap_or_default();
    crate::runtime::shell::normalize_shell_manifest(&mut manifest)?;
    Ok((manifest, bytes))
}

async fn load_sys_manifest(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(SysRunManifest, Option<Vec<u8>>)> {
    let bytes = read_optional(host, &shine_dir.join("sys-manifest.toml")).await?;
    let mut manifest: SysRunManifest = bytes
        .as_deref()
        .map(toml::from_slice)
        .transpose()?
        .unwrap_or_default();
    manifest.normalize_schema_version()?;
    Ok((manifest, bytes))
}

pub(super) fn shell_entry_selected(
    entry: &ShellManifestEntry,
    selection: Option<&crate::runtime::ShellTarget<'_>>,
) -> bool {
    selection.is_none_or(|target| {
        entry.category == target.category
            && target
                .command
                .is_none_or(|command| entry.command == command)
    })
}

pub(super) fn operation_name(operation: PlanOperationV1) -> &'static str {
    operation.as_str()
}

#[cfg(test)]
mod manifest_reader_tests {
    use super::*;
    use crate::runtime::tests::only_reads;
    use crate::runtime::{HostOperation, InMemoryHost};

    #[tokio::test]
    async fn planned_manifest_reader_compatibility() {
        let sys_cases = [
            None,
            Some("# legacy\nentries = []\n"),
            Some(
                "[[entries]]\nos_id = 'test'\nitem_id = 'demo'\nlabel = 'Demo'\nstatus = 'completed'\nupdated_at = 'old'\n[entries.receipt]\ndriver = 'script'\nversion = 99\n",
            ),
            Some("schema_version = 0\n"),
            Some("schema_version = 1\n"),
            Some("schema_version = 2\n"),
            Some("schema_version = -1\n"),
            Some("["),
        ];
        for (domain, cases) in [
            (
                "app",
                crate::install::manifest::APP_MANIFEST_COMPATIBILITY_CASES,
            ),
            ("sys", &sys_cases),
        ] {
            for &input in cases {
                let host = InMemoryHost::new();
                let root = Path::new("/state");
                let path = root.join(format!("{domain}-manifest.toml"));
                if let Some(input) = input {
                    host.put_file(&path, input.as_bytes().to_vec());
                }
                let expected_read = [HostOperation::Read(path.clone())];
                let text = input.unwrap_or_default();
                let bytes = input.map(|value| value.as_bytes().to_vec());
                if domain == "app" {
                    let planned = load_app_manifest(&host, root).await;
                    assert_eq!(host.operations(), expected_read);
                    match input {
                        Some("schema_version = 4\n") => assert_eq!(
                            planned.unwrap_err().to_string(),
                            "app manifest schema version 4 is newer than this Shine supports (3)"
                        ),
                        Some("schema_version = -1\n" | "[") => {
                            assert_eq!(
                                planned.unwrap_err().to_string(),
                                toml::from_str::<AppManifest>(text).unwrap_err().to_string()
                            );
                        }
                        _ => {
                            let mut expected = toml::from_str::<AppManifest>(text).unwrap();
                            expected.schema_version = match input {
                                Some("schema_version = 3\n") => 3,
                                _ => 2,
                            };
                            assert_eq!(planned.unwrap(), (expected, bytes));
                        }
                    }
                } else {
                    let planned = load_sys_manifest(&host, root).await;
                    assert_eq!(host.operations(), expected_read);
                    let direct = SysRunManifest::load(&host, root).await;
                    match input {
                        Some("schema_version = 2\n") => {
                            for error in [planned.unwrap_err(), direct.unwrap_err()] {
                                assert_eq!(
                                    error.to_string(),
                                    "sys manifest schema version 2 is newer than this Shine supports (1)"
                                );
                            }
                        }
                        Some("schema_version = -1\n" | "[") => {
                            let parse_error = toml::from_str::<SysRunManifest>(text).unwrap_err();
                            assert_eq!(planned.unwrap_err().to_string(), parse_error.to_string());
                            assert_eq!(
                                direct.unwrap_err().to_string(),
                                "failed to parse sys manifest"
                            );
                        }
                        _ => {
                            let expected = SysRunManifest {
                                schema_version: 1,
                                ..toml::from_str(text).unwrap()
                            };
                            assert_eq!(direct.unwrap(), expected);
                            assert_eq!(planned.unwrap(), (expected, bytes));
                        }
                    }
                }
                assert!(only_reads(&host.operations()));
                assert_eq!(
                    host.read(&path).await.ok().as_deref(),
                    input.map(str::as_bytes)
                );
            }
        }
    }

    #[tokio::test]
    async fn planned_manifest_reader_preserves_io_errors() {
        let host = crate::runtime::RealHost;
        let root = std::env::temp_dir().join(format!(
            "shine-planned-manifest-read-error-{}",
            uuid::Uuid::new_v4()
        ));
        for domain in ["app", "sys"] {
            let path = root.join(format!("{domain}-manifest.toml"));
            tokio::fs::create_dir_all(&path).await.unwrap();
            let error = if domain == "app" {
                load_app_manifest(&host, &root).await.unwrap_err()
            } else {
                load_sys_manifest(&host, &root).await.unwrap_err()
            };
            assert_eq!(error.to_string(), "reading planned state");
            assert!(error.downcast_ref::<std::io::Error>().is_some());
            if domain == "sys" {
                let error = SysRunManifest::load(&host, &root).await.unwrap_err();
                assert_eq!(error.to_string(), "failed to read sys manifest");
            }
            assert!(path.is_dir());
        }
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }
}
