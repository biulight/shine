use super::{SysDriverKind, SysItemStatus};
use crate::permission::PermissionDeclarationV1;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SysManifest {
    pub version: Option<u32>,
    #[serde(default)]
    pub description: String,
    pub default_profile: Option<String>,
    pub permission_defaults: Option<PermissionDeclarationV1>,
    #[serde(default)]
    pub items: Vec<SysItem>,
    #[serde(skip)]
    pub removed_files: Vec<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, SysProfile>,
}

// Recognize the old name for diagnostics without advertising it as a supported value.
fn preset_driver<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SysDriverKind, D::Error> {
    match String::deserialize(d)?.as_str() {
        "script" => Ok(SysDriverKind::Script),
        "split-dns" => Ok(SysDriverKind::SplitDns),
        "managed-file" => Ok(SysDriverKind::ManagedFile),
        other => Err(serde::de::Error::unknown_variant(
            other,
            &["script", "split-dns"],
        )),
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct SysItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub mode: SysItemMode,
    #[serde(default)]
    pub requires_admin: bool,
    #[serde(default)]
    pub required_env: Vec<String>,
    #[serde(default, deserialize_with = "preset_driver")]
    pub driver: SysDriverKind,
    #[serde(default)]
    pub config: toml::Table,
    #[serde(default)]
    pub detect: Option<SysDetection>,
    #[serde(default)]
    pub install: Option<SysInstall>,
    #[serde(default)]
    pub shell: Vec<SysShellIntegration>,
    #[serde(default)]
    pub permissions: Option<PermissionDeclarationV1>,
}

impl SysItem {
    /// Visibility and automatic bootstrap selection only, not installation support or permission.
    pub fn integrates_with(&self, shell: &str) -> bool {
        self.mode == SysItemMode::Init && !self.shell.is_empty() && self.matches_shell(shell)
    }

    pub fn matches_shell(&self, sys_shell: &str) -> bool {
        self.mode == SysItemMode::Managed
            || self.shell.is_empty()
            || SysShellKind::from_runtime(sys_shell).is_some_and(|shell| {
                self.shell
                    .iter()
                    .any(|integration| integration.shells.contains(&shell))
            })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SysDetection {
    Dpkg {
        packages: Vec<String>,
        #[serde(default)]
        conflicts: Vec<String>,
    },
    Command {
        command: String,
        #[serde(default)]
        version_args: Vec<String>,
    },
    Path {
        path: String,
    },
    Any {
        probes: Vec<SysDetectionProbe>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SysDetectionProbe {
    Command { command: String },
    Path { path: String },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SysInstall {
    Package {
        provider: SysPackageProvider,
        package: String,
        #[serde(default)]
        success_status: Option<SysItemStatus>,
        #[serde(default)]
        success_hint: String,
    },
    Script {
        path: String,
        #[serde(default)]
        success_status: Option<SysItemStatus>,
        #[serde(default)]
        success_hint: String,
    },
}

impl SysInstall {
    pub(in crate::runtime) fn success_status(&self) -> SysItemStatus {
        match self {
            Self::Package { success_status, .. } | Self::Script { success_status, .. } => {
                success_status.unwrap_or(SysItemStatus::Installed)
            }
        }
    }
    pub(in crate::runtime) fn success_hint(&self) -> &str {
        match self {
            Self::Package { success_hint, .. } | Self::Script { success_hint, .. } => success_hint,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum SysPackageProvider {
    Homebrew,
    HomebrewCask,
    Apt,
    Pacman,
    Winget,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SysShellIntegration {
    pub shells: Vec<SysShellKind>,
    pub phase: SysProfilePhase,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub when_command: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, rename = "eval")]
    pub eval_argv: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub fragment: Option<String>,
}

impl SysShellIntegration {
    /// Classify code only; callers retain selection and authorization checks.
    pub(in crate::runtime) fn has_executable_code(&self) -> bool {
        !self.eval_argv.is_empty() || self.source.is_some() || self.fragment.is_some()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SysShellKind {
    Bash,
    Zsh,
    Powershell,
}

impl SysShellKind {
    pub(in crate::runtime) fn for_profile(value: &str) -> anyhow::Result<Self> {
        Self::from_runtime(value)
            .ok_or_else(|| anyhow::anyhow!("unsupported shell for composed sys profile: {value}"))
    }

    pub(in crate::runtime) fn from_runtime(value: &str) -> Option<Self> {
        match value {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "powershell" => Some(Self::Powershell),
            _ => None,
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Powershell => "powershell",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SysItemMode {
    #[default]
    Init,
    Managed,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SysProfile {
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct LoadedSysPreset {
    pub manifest: SysManifest,
    pub root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionSource {
    Items,
    Profile(String),
    DefaultProfile(String),
    Interactive,
    NoItems,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSelection {
    pub item_ids: Vec<String>,
    pub source: SelectionSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SysItemOutcome {
    pub item_id: String,
    pub label: String,
    pub status: SysItemStatus,
    pub detail: String,
    pub logs: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SysUpgradeReport {
    pub updated: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SysUpdateRow {
    pub item_id: String,
    pub label: String,
    pub details: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SysInstalledRow {
    pub item_id: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum SysProfilePhase {
    Login,
    Pre,
    Post,
}

pub const SYS_PROFILE_PHASES: [SysProfilePhase; 3] = [
    SysProfilePhase::Login,
    SysProfilePhase::Pre,
    SysProfilePhase::Post,
];

impl LoadedSysPreset {
    pub fn removed_file_notice(&self) -> Option<String> {
        (!self.manifest.removed_files.is_empty()).then(|| {
            format!(
                "{} [{}]: {}",
                self.root.join("shine.toml").display(),
                self.manifest.removed_files.join(", "),
                super::REMOVED_FILE_DRIVER
            )
        })
    }
}

impl SysManifest {
    pub(super) fn login_enabled(&self, enabled: &std::collections::BTreeSet<String>) -> bool {
        self.items.iter().any(|item| {
            enabled.contains(&item.id)
                && item.shell.iter().any(|s| s.phase == SysProfilePhase::Login)
        })
    }
}

impl SysProfilePhase {
    pub(super) fn for_os(os: &str) -> impl Iterator<Item = Self> {
        SYS_PROFILE_PHASES
            .into_iter()
            .filter(move |phase| *phase != Self::Login || os == "macos")
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellProfileBlockPosition {
    Start,
    End,
}

impl SelectionSource {
    pub fn describe(&self) -> String {
        match self {
            Self::Items => "explicit items".to_string(),
            Self::Profile(name) => format!("profile `{name}`"),
            Self::DefaultProfile(name) => format!("default profile `{name}`"),
            Self::Interactive => "interactive selection".to_string(),
            Self::NoItems => "no selectable items".to_string(),
        }
    }
}
