//! Sys support.

use super::*;
use crate::runtime::{SysProfilePhase, sys_profile::LoginProfile};

pub(super) fn validate_sys_bootstrap_request(request: &SysBootstrapPlanRequest) -> Result<()> {
    if request.os_id.is_empty()
        || request.os_id.contains(['/', '\\'])
        || request.os_id.contains("..")
    {
        bail!("invalid Sys bootstrap os id");
    }
    if request.sys_shell.is_empty() {
        bail!("Sys bootstrap shell identity must not be empty");
    }
    Ok(())
}

pub(super) fn validate_sys_profile_request(request: &SysProfilePlanRequest) -> Result<()> {
    if request.os_id.is_empty()
        || request.os_id.contains(['/', '\\'])
        || request.os_id.contains("..")
    {
        bail!("invalid Sys profile os id");
    }
    if request.item_id.is_empty()
        || request.item_id.contains(['/', '\\'])
        || request.item_id.contains("..")
    {
        bail!("invalid Sys profile item id");
    }
    Ok(())
}

pub(super) fn capture_proxy_env(
    context: &crate::runtime::RuntimeContext,
    state: &mut StateCapture,
) -> Result<()> {
    for (name, value) in &context.proxy_env {
        state.public(
            format!("proxy-env:{name}"),
            format!("plain:{}", sha256_hex(value.as_bytes())),
        )?;
    }
    Ok(())
}

pub(super) async fn observe_sys_detection<H: FileSystemObservationHost>(
    runtime: &CoreRuntime<H>,
    detection: &SysDetection,
    state: &mut StateCapture,
    target: &str,
    permissions: &mut PermissionAccumulator,
) -> Result<bool> {
    match detection {
        SysDetection::Dpkg {
            packages,
            conflicts,
        } => {
            let bytes = read_optional(
                runtime.host(),
                Path::new(crate::runtime::sys_dpkg::STATUS_PATH),
            )
            .await?;
            state.bytes(format!("detection:{target}:dpkg"), bytes.as_deref())?;
            crate::runtime::sys_dpkg::is_present(bytes.as_deref(), packages, conflicts)
        }
        SysDetection::Command {
            command,
            version_args,
        } => {
            if !version_args.is_empty() {
                permissions.implicit(PermissionV1::Command {
                    program: command.clone(),
                });
            }
            observe_command_presence(runtime, command, state, target).await
        }
        SysDetection::Path { path } => {
            let resolved = captured_sys_path(path, &runtime.context().home_dir)?;
            observe_presence(
                runtime.host(),
                state,
                format!("detection:{target}:path"),
                &resolved,
            )
            .await
        }
        SysDetection::Any { probes } => {
            let mut present = false;
            for (index, probe) in probes.iter().enumerate() {
                let found = match probe {
                    SysDetectionProbe::Command { command } => {
                        observe_command_presence(
                            runtime,
                            command,
                            state,
                            &format!("{target}:probe:{index}"),
                        )
                        .await?
                    }
                    SysDetectionProbe::Path { path } => {
                        let resolved = captured_sys_path(path, &runtime.context().home_dir)?;
                        observe_presence(
                            runtime.host(),
                            state,
                            format!("detection:{target}:probe:{index}:path"),
                            &resolved,
                        )
                        .await?
                    }
                };
                present |= found;
            }
            Ok(present)
        }
    }
}

pub(super) async fn observe_command_presence<H: FileSystemObservationHost>(
    runtime: &CoreRuntime<H>,
    command: &str,
    state: &mut StateCapture,
    target: &str,
) -> Result<bool> {
    let mut present = false;
    for (index, candidate) in command_candidates(runtime.context(), command)
        .into_iter()
        .enumerate()
    {
        let observation = observe_command_candidate(runtime.host(), &candidate)
            .await
            .map_err(|error| error.into_anyhow("observing Sys detection command"))?;
        let mut value = observation.source.as_ref().map_or_else(
            || "missing".to_string(),
            |metadata| {
                format!(
                    "{:?}:{}:{}",
                    metadata.kind,
                    metadata.len,
                    metadata.unix_mode.unwrap_or_default()
                )
            },
        );
        if observation
            .source
            .as_ref()
            .is_some_and(|metadata| metadata.kind == FileKind::Symlink)
        {
            match &observation.resolved {
                Some(resolved) => value.push_str(&format!(
                    ":resolved:{}:{:?}:{}:{}",
                    sha256_hex(resolved.path.as_os_str().as_encoded_bytes()),
                    resolved.metadata.kind,
                    resolved.metadata.len,
                    resolved.metadata.unix_mode.unwrap_or_default(),
                )),
                None => value.push_str(":resolved:missing"),
            }
        }
        state.public(format!("detection:{target}:candidate:{index}"), value)?;
        present |= observation.is_executable(runtime.context().platform);
    }
    Ok(present)
}

pub(super) async fn observe_presence(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    label: String,
    path: &Path,
) -> Result<bool> {
    match host.metadata(path).await {
        Ok(metadata) => {
            state.public(
                label,
                format!(
                    "{:?}:{}:{}",
                    metadata.kind,
                    metadata.len,
                    metadata.unix_mode.unwrap_or_default()
                ),
            )?;
            Ok(true)
        }
        Err(error) if error.is_not_found() => {
            state.public(label, "missing")?;
            Ok(false)
        }
        Err(error) => Err(error.into_anyhow("observing Sys detection path")),
    }
}

pub(super) fn sys_bootstrap_code_blocked<H>(
    runtime: &CoreRuntime<H>,
    os_id: &str,
    item: &SysItem,
) -> Result<bool> {
    let Some(SysInstall::Script { path, .. }) = &item.install else {
        return Ok(false);
    };
    let logical = format!("sys/{os_id}/{}", path.replace('\\', "/"));
    if runtime
        .presets()
        .origin(&logical)
        .is_none_or(|origin| origin.source_kind == crate::runtime::PresetSourceKind::Embedded)
    {
        return Ok(false);
    }
    Ok(!runtime.sys_capability_trusted(os_id, item, TrustCapabilityV1::SysBootstrapScript)?)
}

pub(super) fn sys_item_has_executable_profile_code(item: &SysItem) -> bool {
    item.shell
        .iter()
        .any(|integration| integration.has_executable_code())
}

pub(super) fn sys_profile_base_code_present<H>(runtime: &CoreRuntime<H>, os_id: &str) -> bool {
    let ext = if os_id == "windows" { "ps1" } else { "sh" };
    ["pre", "post"].into_iter().any(|phase| {
        runtime
            .presets()
            .get(&format!("sys/{os_id}/profile/base.{phase}.{ext}"))
            .is_some_and(crate::runtime::sys_profile::has_code)
    })
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn bootstrap_profile_snapshot(
        &self,
        os: &str,
        shell: &str,
        login: LoginProfile,
    ) -> Result<SnapshotDigestV1> {
        let mut state = StateCapture::new("bootstrap-profile", PlanOperationV1::SysBootstrap)?;
        capture_sys_profile_state(self, os, shell, login, &mut state).await?;
        Ok(state.finish())
    }
}

pub(super) async fn capture_sys_profile_state<H: FileSystemObservationHost>(
    runtime: &CoreRuntime<H>,
    os_id: &str,
    sys_shell: &str,
    login: LoginProfile,
    state: &mut StateCapture,
) -> Result<()> {
    runtime.check_profile_directories(os_id).await?;
    let owner_path = runtime.sys_profile_owner_path(os_id);
    capture_path_state(runtime.host(), state, "profile-owner".into(), &owner_path).await?;
    state.public(
        "profile-owner-configuration",
        serde_json::to_vec(&runtime.account_config_identity().await?)?,
    )?;
    for phase in SysProfilePhase::for_os(os_id) {
        let path =
            crate::runtime::sys_profile::phase_path(&runtime.context().home_dir, os_id, phase);
        let kind = capture_path_state(
            runtime.host(),
            state,
            format!("profile:{}", phase.as_str()),
            &path,
        )
        .await?;
        crate::runtime::sys_profile::validate_profile_input_kind(&path, kind)?;
    }
    for (index, path) in profile_refresh_paths(runtime.context(), os_id, login)
        .iter()
        .enumerate()
    {
        capture_path_state_checked(
            runtime.host(),
            state,
            format!("shell-profile:{sys_shell}:{index}"),
            path,
            |bytes| {
                if os_id == "macos"
                    || os_id == "windows"
                    || (matches!(os_id, "ubuntu" | "arch") && matches!(sys_shell, "bash" | "zsh"))
                {
                    let text = std::str::from_utf8(bytes)
                        .with_context(|| format!("reading Sys profile {}", path.display()))?;
                    crate::runtime::sys_profile::validate_sys_markers(text, os_id)
                        .with_context(|| format!("checking Sys markers in {}", path.display()))?;
                }
                Ok(())
            },
        )
        .await?;
    }
    Ok(())
}

pub(super) fn add_sys_profile_refresh_permissions(
    context: &crate::runtime::RuntimeContext,
    os_id: &str,
    login: LoginProfile,
    permissions: &mut PermissionAccumulator,
) {
    let owner = context
        .home_dir
        .join(".shine/profile")
        .join(format!("{os_id}-sys.owner.json"));
    for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
        permissions.implicit_for(
            PermissionV1::Filesystem {
                access,
                path: review_path(context, &owner),
            },
            FilesystemPurposeV1::Maintenance,
            "sys/profile",
        );
    }
    for phase in SysProfilePhase::for_os(os_id) {
        let path = crate::runtime::sys_profile::phase_path(&context.home_dir, os_id, phase);
        for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
            permissions.implicit_for(
                PermissionV1::Filesystem {
                    access,
                    path: review_path(context, &path),
                },
                FilesystemPurposeV1::Installation,
                "sys/profile",
            );
        }
    }
    for path in &profile_refresh_paths(context, os_id, login) {
        add_shine_write_permission(
            context,
            permissions,
            path,
            FilesystemPurposeV1::UserTarget,
            &review_path(context, path),
        );
    }
}

pub fn sys_profile_block_paths(
    context: &crate::runtime::RuntimeContext,
    os_id: &str,
) -> Vec<PathBuf> {
    profile_refresh_paths(context, os_id, LoginProfile::Install)
}

fn profile_refresh_paths(
    context: &crate::runtime::RuntimeContext,
    os_id: &str,
    login: LoginProfile,
) -> Vec<PathBuf> {
    match os_id {
        "macos" if !login.reviews_startup() => vec![context.home_dir.join(".zshrc")],
        "macos" => vec![
            context.home_dir.join(".zshrc"),
            context.home_dir.join(".zprofile"),
        ],
        "ubuntu" | "arch" => vec![
            context.home_dir.join(".bashrc"),
            context.home_dir.join(".zshrc"),
        ],
        "windows" => vec![
            context
                .home_dir
                .join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1"),
            context
                .home_dir
                .join("Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1"),
        ],
        _ => context.shell_config_paths.clone(),
    }
}

pub(super) fn validate_sys_request(request: &SysManagedPlanRequest) -> Result<()> {
    if request.os_id.is_empty()
        || request.os_id.contains(['/', '\\'])
        || request.os_id.contains("..")
    {
        bail!("invalid managed Sys os id");
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub(super) enum SysReceiptState {
    Unmodified,
    Modified,
    MissingWithoutBackup,
    MissingWithBackup,
}

pub(super) async fn capture_sys_file(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    files: &mut ReviewedSysFiles,
    label: String,
    path: &Path,
) -> Result<bool> {
    let Some((bytes, mode)) = files.capture_regular(host, path).await? else {
        state.public(label, "missing")?;
        return Ok(false);
    };
    state.public(
        label,
        path_observation(FileKind::File, mode, &sha256_hex(&bytes)),
    )?;
    Ok(true)
}

pub(super) async fn sys_receipt_state<H: FileSystemObservationHost + SplitDnsObservationHost>(
    runtime: &CoreRuntime<H>,
    receipt: &SystemReceipt,
    state: &mut StateCapture,
    target: &str,
    files: &mut ReviewedSysFiles,
) -> Result<SysReceiptState> {
    use SysReceiptState::*;
    match receipt {
        SystemReceipt::ManagedFile(receipt) => {
            if !capture_sys_file(
                runtime.host(),
                state,
                files,
                format!("receipt-resource:{target}"),
                &receipt.destination,
            )
            .await?
            {
                return Ok(if receipt.backup.is_some() {
                    MissingWithBackup
                } else {
                    MissingWithoutBackup
                });
            }
            Ok(
                if files.regular(&receipt.destination)?.0 == receipt.content_hash {
                    Unmodified
                } else {
                    Modified
                },
            )
        }
        SystemReceipt::SplitDns(receipt) => {
            let request = crate::runtime::sys::split_dns_host_request(receipt);
            let observed = runtime.host().inspect_split_dns(&request).await?;
            state.bytes(
                format!("receipt-resource:{target}"),
                observed.exists.then_some(observed.content.as_slice()),
            )?;
            Ok(
                if observed.exists && !crate::runtime::sys::split_dns_owned(&observed, receipt) {
                    Modified
                } else {
                    Unmodified
                },
            )
        }
        SystemReceipt::Script { .. } => Ok(Modified),
    }
}

pub(super) enum SysDesiredState {
    Current,
    Missing,
    ChangeResource,
}

pub(super) async fn sys_desired_state<H: FileSystemObservationHost + SplitDnsObservationHost>(
    runtime: &CoreRuntime<H>,
    os_id: &str,
    item: &SysItem,
    previous: Option<&SystemReceipt>,
    state: &mut StateCapture,
    target: &str,
    permissions: &mut PermissionAccumulator,
) -> Result<SysDesiredState> {
    match item.driver {
        SysDriverKind::SplitDns => {
            permissions.implicit(PermissionV1::System {
                capability: "split-dns".to_string(),
                resource: Some("private-domain".to_string()),
            });
            let desired = split_dns_receipt(&runtime.split_dns_item_request(os_id, item, true)?)?;
            let request = crate::runtime::sys::split_dns_host_request(&desired);
            let observed = runtime.host().inspect_split_dns(&request).await?;
            state.bytes(
                format!("resource:{target}"),
                observed.exists.then_some(observed.content.as_slice()),
            )?;
            if observed.exists && !crate::runtime::sys::split_dns_owned(&observed, &desired) {
                bail!("split DNS destination has a different owner");
            }
            Ok(if !observed.exists {
                SysDesiredState::Missing
            } else if previous.is_some_and(|previous| split_dns_receipt_matches(previous, &desired))
                && observed.content == request.content
            {
                SysDesiredState::Current
            } else {
                SysDesiredState::ChangeResource
            })
        }
        SysDriverKind::ManagedFile => bail!(crate::runtime::REMOVED_FILE_DRIVER),
        SysDriverKind::Script => Ok(SysDesiredState::ChangeResource),
    }
}

pub(super) fn split_dns_receipt_matches(
    previous: &SystemReceipt,
    desired: &crate::runtime::SplitDnsReceipt,
) -> bool {
    matches!(previous, SystemReceipt::SplitDns(previous)
        if previous.version == desired.version
            && previous.os_id == desired.os_id
            && previous.item_id == desired.item_id
            && previous.domain == desired.domain
            && previous.servers == desired.servers
            && previous.resource == desired.resource)
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Inventory uses presence only. Never run a version command.
    pub async fn installed_sys_software(&self, item: &SysItem) -> Option<bool> {
        let detect = item.detect.as_ref()?;
        if matches!(detect, SysDetection::Dpkg { .. })
            && self
                .host()
                .metadata(Path::new(crate::runtime::sys_dpkg::STATUS_PATH))
                .await
                .is_err()
        {
            return None;
        }
        let mut state = StateCapture::new("sys-list", PlanOperationV1::SysBootstrap).ok()?;
        observe_sys_detection(
            self,
            detect,
            &mut state,
            &item.id,
            &mut PermissionAccumulator::default(),
        )
        .await
        .ok()
    }
}
