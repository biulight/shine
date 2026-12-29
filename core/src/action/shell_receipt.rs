//! Shared receipt delivery rules. Persisted DTOs retain their existing wire fields.
use std::path::{Path, PathBuf};

pub const RUNTIME_BOUND_LAUNCHER_FORMAT: &str = "runtime-bound-v1";
pub const LIVE_BUN_LAUNCHER_FORMAT: &str = "live-bun-v2";
pub const WINDOWS_LIVE_BUN_FORMAT: &str = "live-bun-v3";
const WINDOWS_UTF8_BUN_FORMAT: &str = "windows-bun-utf8-v1";
pub const NATIVE_CMD_LAUNCHER_FORMAT: &str = "native-cmd-v2";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptMode {
    Snapshot,
    Live,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptRuntime {
    Native,
    Bun,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptDependencies {
    Disabled,
    Locked,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LauncherFormat {
    Legacy,
    NativeCmdV2,
    LiveBunV2 { config_dir: PathBuf },
    LiveBunV3 { config_dir: PathBuf },
    WindowsUtf8Bun { config_dir: PathBuf },
    RuntimeBoundV1 { config_dir: PathBuf },
}
impl LauncherFormat {
    pub fn config_dir(&self) -> Option<&Path> {
        match self {
            Self::Legacy | Self::NativeCmdV2 => None,
            Self::LiveBunV2 { config_dir }
            | Self::LiveBunV3 { config_dir }
            | Self::WindowsUtf8Bun { config_dir }
            | Self::RuntimeBoundV1 { config_dir } => Some(config_dir),
        }
    }

    pub fn name(&self) -> Option<&'static str> {
        match self {
            Self::Legacy => None,
            Self::NativeCmdV2 => Some(NATIVE_CMD_LAUNCHER_FORMAT),
            Self::RuntimeBoundV1 { .. } => Some(RUNTIME_BOUND_LAUNCHER_FORMAT),
            Self::LiveBunV2 { .. } => Some(LIVE_BUN_LAUNCHER_FORMAT),
            Self::LiveBunV3 { .. } => Some(WINDOWS_LIVE_BUN_FORMAT),
            Self::WindowsUtf8Bun { .. } => Some(WINDOWS_UTF8_BUN_FORMAT),
        }
    }
}

pub(crate) struct ShellReceiptConfiguration<'a> {
    pub format: Option<&'a str>,
    pub config_dir: Option<&'a Path>,
    pub mode: &'a str,
    pub runtime: &'a str,
    pub source: &'a Path,
    pub transforms: &'a [String],
    pub needs_source: bool,
    pub dependencies: Option<&'a str>,
}
#[derive(Debug)]
pub(crate) struct ValidatedShellConfiguration {
    pub mode: ReceiptMode,
    pub runtime: ReceiptRuntime,
    pub dependencies: ReceiptDependencies,
    pub format: LauncherFormat,
}
impl<'a> ShellReceiptConfiguration<'a> {
    pub fn validate(self) -> anyhow::Result<ValidatedShellConfiguration> {
        use anyhow::bail;
        let mode = match self.mode {
            "snapshot" => ReceiptMode::Snapshot,
            "live" => ReceiptMode::Live,
            _ => bail!("Shell launcher receipt contains an unsupported mode"),
        };
        let runtime = match self.runtime {
            "native" => ReceiptRuntime::Native,
            "bun" => ReceiptRuntime::Bun,
            value => bail!("unsupported Shell launcher runtime in receipt: {value}"),
        };
        let dependencies = match self.dependencies {
            None => ReceiptDependencies::Disabled,
            Some("locked") => ReceiptDependencies::Locked,
            Some(value) => bail!("unsupported Shell Bun dependency mode in receipt: {value}"),
        };
        let transformed_live = mode == ReceiptMode::Live && !self.transforms.is_empty();
        let valid_root = |root: &Path| {
            root.is_absolute()
                && !root
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                && root
                    .to_str()
                    .is_some_and(|text| !text.contains(['\n', '\r', '\0']))
        };
        let format = match (self.format, self.config_dir) {
            (None, None) => LauncherFormat::Legacy,
            (Some(NATIVE_CMD_LAUNCHER_FORMAT), None)
                if runtime == ReceiptRuntime::Native
                    && self.source.extension() == Some(std::ffi::OsStr::new("ps1")) =>
            {
                LauncherFormat::NativeCmdV2
            }
            (
                Some(version @ (LIVE_BUN_LAUNCHER_FORMAT | WINDOWS_LIVE_BUN_FORMAT)),
                Some(config_dir),
            ) if transformed_live
                && runtime == ReceiptRuntime::Bun
                && !self.needs_source
                && valid_root(config_dir) =>
            {
                let config_dir = config_dir.to_owned();
                if version == WINDOWS_LIVE_BUN_FORMAT {
                    LauncherFormat::LiveBunV3 { config_dir }
                } else {
                    LauncherFormat::LiveBunV2 { config_dir }
                }
            }
            (Some(WINDOWS_UTF8_BUN_FORMAT), Some(config_dir))
                if valid_root(config_dir)
                    && runtime == ReceiptRuntime::Bun
                    && !self.needs_source =>
            {
                LauncherFormat::WindowsUtf8Bun {
                    config_dir: config_dir.to_owned(),
                }
            }
            (Some(RUNTIME_BOUND_LAUNCHER_FORMAT), Some(config_dir))
                if valid_root(config_dir)
                    && match runtime {
                        ReceiptRuntime::Native => {
                            transformed_live && dependencies == ReceiptDependencies::Disabled
                        }
                        ReceiptRuntime::Bun => !transformed_live && !self.needs_source,
                    } =>
            {
                LauncherFormat::RuntimeBoundV1 {
                    config_dir: config_dir.to_owned(),
                }
            }
            _ => bail!("unsupported or inconsistent Shell launcher format in receipt"),
        };
        Ok(ValidatedShellConfiguration {
            mode,
            runtime,
            dependencies,
            format,
        })
    }
}
