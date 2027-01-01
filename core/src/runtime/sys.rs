mod file_claims;
pub(super) use file_claims::SysFileClaims;
mod inspect;
mod lifecycle;
mod transaction;
use super::sys_action_executor::{ReviewedSysFiles, SysReceiptTransitionV1};
use super::sys_manifest::config_string as sys_config_string;
use crate::action::{
    ActionIrV1, DeclarativeActionV1, ManagedFileRemoveSpecV1, ManagedFileRemoveWithBackupSpecV1,
    SysSplitDnsStateV1,
};
use crate::install::hash_content;
use crate::lifecycle::LifecycleEffect;
use crate::lifecycle::{
    LifecycleOperation, LifecycleOutcomeV1, LifecycleResultV1, LifecycleStatus,
};
use crate::runtime::{
    CoreRuntime, FileSystemHost, PrivilegedFileSystemHost, RuntimeEvent, RuntimeInteraction,
    RuntimeObserver, SplitDnsHost, SplitDnsRequest, SplitDnsState, SysInstalledRow, SysItem,
    SysItemMode, SysItemOutcome, SysUpdateRow, SysUpgradeReport,
};
use anyhow::Context;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

pub const REMOVED_FILE_DRIVER: &str = "Sys managed-file was removed in Shine 3.0. Move file delivery to an App preset or remove the old declaration.";
pub const RECEIPT_VERSION: u32 = 1;
pub const SYS_MANIFEST_FILE: &str = "sys-manifest.toml";
pub const SYS_MANIFEST_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SysDriverKind {
    #[default]
    Script,
    SplitDns,
    ManagedFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SysItemStatus {
    Installed,
    AlreadyInstalled,
    Skipped,
    Updated,
    NeedsAction,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "driver", rename_all = "kebab-case")]
pub enum SystemReceipt {
    Script { version: u32 },
    SplitDns(SplitDnsReceipt),
    ManagedFile(ManagedFileReceipt),
}

impl SystemReceipt {
    pub fn script() -> Self {
        Self::Script {
            version: RECEIPT_VERSION,
        }
    }

    pub fn driver(&self) -> SysDriverKind {
        match self {
            Self::Script { .. } => SysDriverKind::Script,
            Self::SplitDns(_) => SysDriverKind::SplitDns,
            Self::ManagedFile(_) => SysDriverKind::ManagedFile,
        }
    }

    pub fn requires_admin(&self) -> bool {
        match self {
            Self::Script { .. } => false,
            Self::SplitDns(_) => true,
            Self::ManagedFile(receipt) => receipt.privileged,
        }
    }

    pub fn ensure_supported(&self) -> Result<()> {
        let version = match self {
            Self::Script { version } => *version,
            Self::SplitDns(receipt) => receipt.version,
            Self::ManagedFile(receipt) => receipt.version,
        };
        if version != RECEIPT_VERSION {
            bail!("unsupported system resource receipt version {version}");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SplitDnsReceipt {
    pub version: u32,
    pub os_id: String,
    pub item_id: String,
    pub domain: String,
    pub servers: Vec<String>,
    pub resource: String,
    pub content_hash: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedFileReceipt {
    pub version: u32,
    pub destination: PathBuf,
    pub backup: Option<PathBuf>,
    pub content_hash: u64,
    pub privileged: bool,
    pub restart_hint: Option<String>,
}
impl ManagedFileReceipt {
    pub const BACKUP_REQUIRES_TARGET: &'static str = "Resource missing. A backup is recorded. Shine cannot restore it without the managed file. Keep the backup and receipt, and restore the exact managed file before disabling.";
}

#[derive(Clone, Debug)]
pub struct ResourceOutcome {
    pub changed: bool,
    pub effects: Vec<LifecycleEffect>,
    pub detail: String,
    pub receipt: Option<SystemReceipt>,
    pub restart_hint: Option<String>,
}

#[derive(Debug)]
pub struct ResourceConflict {
    message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitDnsDomainRequest {
    pub os_id: String,
    pub item_id: String,
    pub domain: String,
    pub servers: String,
    pub dry_run: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SysManagedAction {
    Apply,
    Remove,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SysManagedRequest {
    pub os_id: String,
    pub target: Option<String>,
    pub action: SysManagedAction,
    pub dry_run: bool,
    pub operation: LifecycleOperation,
}

#[derive(Clone, Debug)]
pub struct SysManagedReport {
    pub items: Vec<SysItemOutcome>,
    pub summary: SysUpgradeReport,
    pub lifecycle: LifecycleResultV1,
}

pub(super) fn split_dns_uses_file(os_id: &str) -> bool {
    matches!(os_id, "macos" | "ubuntu")
}

// Windows addresses the marked NRPT rule by item. Its namespace is editable.
pub(super) fn split_dns_resource_key<'a>(
    os_id: &'a str,
    item_id: &'a str,
    resource: &'a Path,
) -> (&'a str, &'a Path) {
    (
        os_id,
        if os_id == "windows" {
            Path::new(item_id)
        } else {
            resource
        },
    )
}

pub(in crate::runtime) fn split_dns_receipt(
    request: &SplitDnsDomainRequest,
) -> Result<SplitDnsReceipt> {
    let domain = normalize_dns_domain(&request.domain)?;
    let servers = normalize_dns_servers(&request.servers)?;
    let resource = split_dns_resource(&request.os_id, &request.item_id, &domain)?;
    Ok(SplitDnsReceipt {
        version: RECEIPT_VERSION,
        os_id: request.os_id.clone(),
        item_id: request.item_id.clone(),
        domain,
        servers,
        resource,
        content_hash: None,
    })
}

fn split_dns_resource(os: &str, id: &str, domain: &str) -> Result<String> {
    Ok(match os {
        "macos" => format!("/etc/resolver/{domain}"),
        "ubuntu" => format!("/etc/systemd/resolved.conf.d/shine-split-dns-{id}.conf"),
        "windows" => format!(".{domain}"),
        other => bail!("split-dns is unsupported on `{other}`"),
    })
}

fn normalize_dns_domain(domain: &str) -> Result<String> {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = !domain.is_empty()
        && domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .chars()
                    .next()
                    .is_some_and(|value| value.is_ascii_alphanumeric())
                && label
                    .chars()
                    .last()
                    .is_some_and(|value| value.is_ascii_alphanumeric())
                && label
                    .chars()
                    .all(|value| value.is_ascii_alphanumeric() || value == '-')
        });
    if !valid {
        bail!("invalid private DNS domain `{domain}`");
    }
    Ok(domain)
}

fn normalize_dns_servers(servers: &str) -> Result<Vec<String>> {
    let servers = servers
        .split([',', ' ', '\t', '\n'])
        .map(str::trim)
        .filter(|server| !server.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if servers.is_empty() {
        bail!("PRIVATE_DNS_SERVERS must contain at least one server");
    }
    for server in &servers {
        server
            .parse::<std::net::IpAddr>()
            .with_context(|| format!("invalid DNS server address `{server}`"))?;
    }
    Ok(servers)
}

fn split_dns_marker(item_id: &str) -> String {
    format!("Managed by shine: split-dns:{item_id}")
}

fn split_dns_content(receipt: &SplitDnsReceipt) -> Vec<u8> {
    let marker = split_dns_marker(&receipt.item_id);
    if receipt.os_id == "windows" {
        return format!(
            "{marker}\n{}\n{}",
            receipt.resource,
            receipt.servers.join(",")
        )
        .into_bytes();
    }
    if receipt.os_id == "macos" {
        let servers = receipt
            .servers
            .iter()
            .map(|server| format!("nameserver {server}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("# {marker}\n{servers}\n").into_bytes()
    } else {
        format!(
            "# {marker}\n[Resolve]\nDNS={}\nDomains=~{}\n",
            receipt.servers.join(" "),
            receipt.domain
        )
        .into_bytes()
    }
}

pub(super) fn split_dns_host_request(receipt: &SplitDnsReceipt) -> SplitDnsRequest {
    SplitDnsRequest {
        os_id: receipt.os_id.clone(),
        item_id: receipt.item_id.clone(),
        domain: receipt.domain.clone(),
        servers: receipt.servers.clone(),
        resource: PathBuf::from(&receipt.resource),
        content: split_dns_content(receipt),
    }
}

impl<H: FileSystemHost + SplitDnsHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn split_dns_up_to_date(
        &self,
        request: &SplitDnsDomainRequest,
    ) -> Result<bool> {
        let desired = split_dns_receipt(request)?;
        let host_request = split_dns_host_request(&desired);
        let state = self.host.inspect_split_dns(&host_request).await?;
        Ok(split_dns_state_matches(&state, &host_request))
    }

    pub(in crate::runtime) async fn apply_split_dns(
        &self,
        request: SplitDnsDomainRequest,
        previous: Option<&SystemReceipt>,
    ) -> Result<ResourceOutcome> {
        if let Some(previous) = previous {
            previous.ensure_supported()?;
        }
        let mut desired = split_dns_receipt(&request)?;
        if desired.os_id == "ubuntu" && !self.context.linux_split_dns_ready {
            bail!(
                "systemd-resolved's DNS stub listener (127.0.0.53) appears to be disabled on this host, likely because another service is bound to port 53 (e.g. a coredns/dnsmasq container). Split DNS routing via /etc/systemd/resolved.conf.d only takes effect when applications query that stub -- with it disabled, this change would be written but silently ineffective. Re-enable `DNSStubListener` in systemd-resolved, or point /etc/resolv.conf at whatever is actually resolving DNS on this host, before retrying."
            );
        }
        if request.dry_run {
            return Ok(ResourceOutcome {
                changed: true,
                effects: vec![LifecycleEffect::ResourceWritePreviewed],
                detail: format!("{} -> {}", desired.domain, desired.servers.join(", ")),
                receipt: Some(SystemReceipt::SplitDns(desired)),
                restart_hint: None,
            });
        }
        let _guard = self.action_io().acquire_privileged_operation().await?;
        let host_request = split_dns_host_request(&desired);
        let state = self.host.inspect_split_dns(&host_request).await?;
        if state.exists && !split_dns_owned(&state, &desired) {
            bail!(
                "split DNS destination {} exists but is not owned by shine",
                desired.resource
            );
        }
        let changed = !split_dns_state_matches(&state, &host_request);
        if changed {
            self.io().apply_split_dns(&host_request).await?;
        }
        if let Some(SystemReceipt::SplitDns(previous)) = previous
            && split_dns_resource_key(
                &previous.os_id,
                &previous.item_id,
                Path::new(&previous.resource),
            ) != split_dns_resource_key(
                &desired.os_id,
                &desired.item_id,
                Path::new(&desired.resource),
            )
        {
            remove_split_dns_unlocked(&self.io(), previous).await?;
        }
        desired.content_hash = Some(hash_content(&host_request.content));
        Ok(ResourceOutcome {
            changed,
            effects: changed
                .then_some(LifecycleEffect::ResourceWritten)
                .into_iter()
                .collect(),
            detail: format!("{} -> {}", desired.domain, desired.servers.join(", ")),
            receipt: Some(SystemReceipt::SplitDns(desired)),
            restart_hint: None,
        })
    }

    pub(in crate::runtime) async fn remove_split_dns(
        &self,
        receipt: &SplitDnsReceipt,
        dry_run: bool,
    ) -> Result<ResourceOutcome> {
        remove_split_dns_with_host(&self.action_io(), receipt, dry_run).await
    }
}

async fn remove_split_dns_with_host(
    host: &(impl SplitDnsHost + PrivilegedFileSystemHost),
    receipt: &SplitDnsReceipt,
    dry_run: bool,
) -> Result<ResourceOutcome> {
    receipt.ensure_version()?;
    if dry_run {
        return Ok(ResourceOutcome {
            changed: true,
            effects: vec![LifecycleEffect::ResourceRemovePreviewed],
            detail: format!("remove split DNS for {}", receipt.domain),
            receipt: None,
            restart_hint: None,
        });
    }
    let _guard = host.acquire_privileged_operation().await?;
    remove_split_dns_unlocked(host, receipt).await
}

async fn remove_split_dns_unlocked(
    host: &impl SplitDnsHost,
    receipt: &SplitDnsReceipt,
) -> Result<ResourceOutcome> {
    let request = split_dns_host_request(receipt);
    let state = host.inspect_split_dns(&request).await?;
    if state.exists && !split_dns_owned(&state, receipt) {
        bail!(
            "refusing to remove non-shine split DNS resource {}",
            receipt.resource
        );
    }
    if state.exists {
        host.remove_split_dns(&request).await?;
    }
    Ok(ResourceOutcome {
        changed: state.exists,
        effects: state
            .exists
            .then_some(LifecycleEffect::ResourceRemoved)
            .into_iter()
            .collect(),
        detail: format!("split DNS for {} removed", receipt.domain),
        receipt: None,
        restart_hint: None,
    })
}

impl SplitDnsReceipt {
    fn ensure_version(&self) -> Result<()> {
        if self.version != RECEIPT_VERSION {
            bail!(
                "unsupported system resource receipt version {}",
                self.version
            );
        }
        Ok(())
    }
}

pub(super) fn split_dns_owned(state: &SplitDnsState, receipt: &SplitDnsReceipt) -> bool {
    let marker = split_dns_marker(&receipt.item_id);
    let expected = if receipt.os_id == "windows" {
        marker
    } else {
        format!("# {marker}")
    };
    String::from_utf8_lossy(&state.content).lines().next() == Some(expected.as_str())
}

fn split_dns_state_matches(state: &SplitDnsState, request: &SplitDnsRequest) -> bool {
    state.exists && state.content == request.content
}

impl ResourceConflict {
    pub fn user_modified(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

struct PreparedSysTransaction {
    action_ir: ActionIrV1,
    receipt: SysReceiptTransitionV1,
    outcome: ResourceOutcome,
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost,
{
    /// Core-owned managed Sys lifecycle. Selection and receipt assessment are
    /// performed once and reused for authorization, mutation and reporting.
    async fn sys_managed_up_to_date(&self, os_id: &str, item: &SysItem) -> Result<bool> {
        match item.driver {
            SysDriverKind::SplitDns => {
                let request = self.split_dns_item_request(os_id, item, false)?;
                self.split_dns_up_to_date(&request).await
            }
            SysDriverKind::ManagedFile => bail!(REMOVED_FILE_DRIVER),
            SysDriverKind::Script => Ok(false),
        }
    }

    async fn apply_system_item(
        &self,
        os_id: &str,
        item: &SysItem,
        previous: Option<&SystemReceipt>,
        dry_run: bool,
    ) -> Result<ResourceOutcome> {
        match item.driver {
            SysDriverKind::SplitDns => {
                self.apply_split_dns(self.split_dns_item_request(os_id, item, dry_run)?, previous)
                    .await
            }
            SysDriverKind::ManagedFile => bail!(REMOVED_FILE_DRIVER),
            SysDriverKind::Script => bail!("script is not a built-in system resource driver"),
        }
    }

    async fn remove_system_receipt(
        &self,
        receipt: &SystemReceipt,
        dry_run: bool,
    ) -> Result<ResourceOutcome> {
        receipt.ensure_supported()?;
        match receipt {
            SystemReceipt::SplitDns(receipt) => self.remove_split_dns(receipt, dry_run).await,
            SystemReceipt::ManagedFile(_) => bail!("File removal requires a reviewed transaction"),
            SystemReceipt::Script { .. } => {
                bail!("script receipt is not a managed system resource")
            }
        }
    }
}

impl<H> CoreRuntime<H> {
    pub(super) fn split_dns_item_request(
        &self,
        os_id: &str,
        item: &SysItem,
        dry_run: bool,
    ) -> Result<SplitDnsDomainRequest> {
        let domain_key = sys_config_string(&item.config, "domain_env")?;
        let servers_key = sys_config_string(&item.config, "servers_env")?;
        Ok(SplitDnsDomainRequest {
            os_id: os_id.to_string(),
            item_id: item.id.clone(),
            domain: self
                .context
                .env
                .get(&domain_key)
                .cloned()
                .with_context(|| format!("missing environment variable `{domain_key}`"))?,
            servers: self
                .context
                .env
                .get(&servers_key)
                .cloned()
                .with_context(|| format!("missing environment variable `{servers_key}`"))?,
            dry_run,
        })
    }
}

pub(super) fn captured_sys_path(raw: &str, home: &Path) -> Result<PathBuf> {
    if raw == "$HOME" || raw == "~" {
        return Ok(home.to_path_buf());
    }
    if let Some(rest) = raw
        .strip_prefix("$HOME/")
        .or_else(|| raw.strip_prefix("~/"))
    {
        if rest
            .split(['/', '\\'])
            .any(|part| matches!(part, "" | "." | ".."))
        {
            bail!("invalid managed Sys target");
        }
        return Ok(home.join(rest));
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        bail!("managed Sys target must be absolute or HOME-relative");
    }
    Ok(path)
}

impl SysRunEntry {
    pub fn legacy_file(&self) -> Option<&ManagedFileReceipt> {
        match &self.receipt {
            Some(SystemReceipt::ManagedFile(file)) => Some(file),
            _ => None,
        }
    }
}

impl SysRunManifest {
    pub(super) fn ensure_bootstrap_item_unowned(&self, os_id: &str, item_id: &str) -> Result<()> {
        if self
            .entries
            .iter()
            .any(|entry| entry.os_id == os_id && entry.item_id == item_id && entry.managed)
        {
            anyhow::bail!(
                "sys item `{item_id}` still has a managed installation; run `shine sys disable -- {item_id}` before bootstrapping it"
            );
        }
        Ok(())
    }

    /// Only explicit apply can select an item without a managed record on this OS.
    pub(in crate::runtime) fn selected_managed_items<'a>(
        &self,
        operation: LifecycleOperation,
        os_id: &str,
        target: Option<&str>,
        items: &'a [SysItem],
    ) -> Result<Vec<&'a SysItem>> {
        let recorded: BTreeSet<_> = self
            .entries
            .iter()
            .filter(|entry| entry.os_id == os_id && entry.managed && entry.legacy_file().is_none())
            .map(|entry| entry.item_id.as_str())
            .collect();
        if let Some(id) = target {
            let entry = self.unique_entry(os_id, id)?;
            if entry.is_some_and(|e| e.legacy_file().is_some()) {
                bail!(
                    "{REMOVED_FILE_DRIVER} Review the old record with shine sys info {id} before using shine sys disable -- {id}."
                );
            }
            let Some(item) = items.iter().find(|item| item.id == id) else {
                if recorded.contains(id) {
                    bail!(
                        "managed sys item `{id}`: preset missing for {os_id}. Restore the preset before reapplying it."
                    );
                }
                bail!("unknown sys item `{id}` for {os_id}");
            };
            if item.mode != SysItemMode::Managed {
                bail!(
                    "sys item `{id}` is a bootstrap item and cannot be applied as a managed setting"
                );
            }
            if entry.is_some_and(|e| !e.managed && e.profile_enabled) {
                bail!(
                    "sys item {id:?} still has an enabled software integration. Run shine sys disable -- {id} before changing its type."
                );
            }
            if operation == LifecycleOperation::Upgrade && !recorded.contains(id) {
                let separator = if id.starts_with('-') { "-- " } else { "" };
                bail!(
                    "managed sys item `{id}` is not installed for {os_id}. Run `shine sys enable {separator}{id}` first."
                );
            }
            return Ok(vec![item]);
        }
        Ok(items
            .iter()
            .filter(|item| item.mode == SysItemMode::Managed && recorded.contains(item.id.as_str()))
            .collect())
    }
}

impl fmt::Display for ResourceConflict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ResourceConflict {}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SysRunManifest {
    #[serde(default = "legacy_manifest_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<SysRunEntry>,
}

fn legacy_manifest_schema_version() -> u32 {
    0
}

impl Default for SysRunManifest {
    fn default() -> Self {
        Self {
            schema_version: SYS_MANIFEST_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SysRunEntry {
    pub os_id: String,
    pub item_id: String,
    pub label: String,
    pub status: SysItemStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    pub updated_at: String,
    #[serde(default)]
    pub managed: bool,
    #[serde(default = "default_profile_enabled")]
    pub profile_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<SystemReceipt>,
}

fn default_profile_enabled() -> bool {
    true
}

impl SysRunManifest {
    /// Software and managed settings share one identity per operating system.
    pub fn unique_entry(&self, os: &str, id: &str) -> Result<Option<&SysRunEntry>> {
        let mut matching = self
            .entries
            .iter()
            .filter(|e| e.os_id == os && e.item_id == id);
        let entry = matching.next();
        anyhow::ensure!(
            matching.next().is_none(),
            "Conflicting Sys installation records. Preserve the receipts."
        );
        Ok(entry)
    }

    /// Normalize the container schema independently of inner receipt versions.
    pub(super) fn normalize_schema_version(&mut self) -> Result<()> {
        match self.schema_version {
            0 => self.schema_version = SYS_MANIFEST_SCHEMA_VERSION,
            SYS_MANIFEST_SCHEMA_VERSION => {}
            version => bail!(
                "sys manifest schema version {version} is newer than this Shine supports ({SYS_MANIFEST_SCHEMA_VERSION})"
            ),
        }
        Ok(())
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut manifest: Self = toml::from_slice(bytes).context("failed to parse sys manifest")?;
        manifest.normalize_schema_version()?;
        Ok(manifest)
    }

    pub async fn load(
        host: &impl crate::runtime::FileSystemObservationHost,
        shine_dir: &Path,
    ) -> Result<Self> {
        Ok(load_manifest_snapshot(host, shine_dir).await?.0)
    }

    /// Read receipts for a user-facing operation, omitting malformed TOML from diagnostics.
    pub async fn inspect(
        host: &impl crate::runtime::FileSystemObservationHost,
        shine_dir: &Path,
    ) -> Result<Self> {
        Self::load(host, shine_dir)
            .await
            .map_err(super::inspection::manifest_diagnostic("sys"))
    }

    pub async fn save(&self, host: &impl FileSystemHost, shine_dir: &Path) -> Result<()> {
        save_manifest_with_host(host, shine_dir, self).await
    }

    pub fn upsert(&mut self, entry: SysRunEntry) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|existing| existing.os_id == entry.os_id && existing.item_id == entry.item_id)
        {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
    }
}

fn split_dns_action_state(receipt: &SplitDnsReceipt) -> Result<SysSplitDnsStateV1> {
    let content_hash = receipt
        .content_hash
        .unwrap_or_else(|| hash_content(&split_dns_content(receipt)));
    Ok(SysSplitDnsStateV1 {
        os_id: receipt.os_id.clone(),
        item_id: receipt.item_id.clone(),
        domain: receipt.domain.clone(),
        servers: receipt.servers.clone(),
        resource: PathBuf::from(&receipt.resource),
        content_hash,
    })
}

pub(super) async fn load_manifest_snapshot(
    host: &impl crate::runtime::FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(SysRunManifest, Option<Vec<u8>>)> {
    let path = shine_dir.join(SYS_MANIFEST_FILE);
    match host.read(&path).await {
        Ok(bytes) => Ok((SysRunManifest::parse(&bytes)?, Some(bytes))),
        Err(error) if error.is_not_found() => Ok((SysRunManifest::default(), None)),
        Err(error) => Err(error.into_anyhow("failed to read sys manifest")),
    }
}

pub(crate) async fn save_manifest_with_host(
    host: &impl FileSystemHost,
    shine_dir: &Path,
    manifest: &SysRunManifest,
) -> Result<()> {
    if manifest.schema_version != SYS_MANIFEST_SCHEMA_VERSION {
        bail!(
            "cannot write sys manifest schema version {}; expected {SYS_MANIFEST_SCHEMA_VERSION}",
            manifest.schema_version
        );
    }
    let content = toml::to_string_pretty(manifest).context("failed to serialize sys manifest")?;
    host.write_atomic(&shine_dir.join(SYS_MANIFEST_FILE), content.as_bytes())
        .await
        .map_err(|error| error.into_anyhow("failed to write sys manifest"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        InMemoryHost, PresetSnapshot, PresetSourceKind, RealHost, RuntimeContext, RuntimePlatform,
    };

    #[test]
    fn split_dns_new_receipt_rejects_unrecognized_os() {
        let error = split_dns_receipt(&SplitDnsDomainRequest {
            os_id: "unrecognized".into(),
            item_id: "split-dns".into(),
            domain: "corp.test".into(),
            servers: "10.0.0.53".into(),
            dry_run: false,
        })
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "split-dns is unsupported on `unrecognized`"
        );
    }

    #[tokio::test]
    async fn manifest_and_receipt_versions_are_owned_by_core() {
        let root =
            std::env::temp_dir().join(format!("shine-sys-manifest-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&root).await.unwrap();
        let path = root.join(SYS_MANIFEST_FILE);
        tokio::fs::write(&path, "entries = []\n").await.unwrap();
        let legacy = SysRunManifest::load(&RealHost, &root).await.unwrap();
        assert_eq!(legacy.schema_version, SYS_MANIFEST_SCHEMA_VERSION);
        legacy.save(&RealHost, &root).await.unwrap();

        let receipt = SystemReceipt::ManagedFile(ManagedFileReceipt {
            version: RECEIPT_VERSION,
            destination: PathBuf::from("/managed"),
            backup: None,
            content_hash: 1,
            privileged: false,
            restart_hint: None,
        });
        receipt.ensure_supported().unwrap();
        assert_eq!(receipt.driver(), SysDriverKind::ManagedFile);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn split_dns_entry_owns_exactly_one_privileged_operation_lock() {
        let runtime = CoreRuntime::new(
            InMemoryHost::new(),
            RuntimeContext::isolated(
                PathBuf::from("/home/test"),
                PathBuf::from("/home/test/.shine"),
                PathBuf::from("/presets"),
                PathBuf::from("/bin"),
                RuntimePlatform::Macos,
            ),
            PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
        );

        runtime
            .apply_split_dns(
                SplitDnsDomainRequest {
                    os_id: "macos".to_string(),
                    item_id: "corp".to_string(),
                    domain: "corp.example".to_string(),
                    servers: "10.0.0.53".to_string(),
                    dry_run: false,
                },
                None,
            )
            .await
            .unwrap();

        assert_eq!(
            runtime
                .host()
                .operations()
                .iter()
                .filter(|operation| matches!(
                    operation,
                    crate::runtime::HostOperation::AcquirePrivilegedOperation
                ))
                .count(),
            1
        );
    }
}
