//! Stable metadata diagnostic identity, independent of names and error prose.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MetadataDiagnosticKind {
    MissingReference,
    DuplicateCommand,
    DuplicateTarget,
    BunDependencyPolicy,
    MissingMetadata,
    InvalidMetadata,
    RemovedSysFile,
}

impl MetadataDiagnosticKind {
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::MissingReference => "missing_reference",
            Self::DuplicateCommand => "duplicate_command",
            Self::DuplicateTarget => "duplicate_target",
            Self::BunDependencyPolicy => "bun_dependency_policy",
            Self::MissingMetadata => "missing_metadata",
            Self::InvalidMetadata => "invalid_metadata",
            Self::RemovedSysFile => "sys_managed_file_removed",
        }
    }
}

#[derive(Debug)]
pub(super) struct MetadataDiagnosticError {
    pub(super) kind: MetadataDiagnosticKind,
    message: String,
}

impl MetadataDiagnosticError {
    pub(super) fn new(kind: MetadataDiagnosticKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(super) fn wrap(kind: MetadataDiagnosticKind, error: anyhow::Error) -> anyhow::Error {
        Self::new(kind, format!("{error:#}")).into()
    }
}

impl fmt::Display for MetadataDiagnosticError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for MetadataDiagnosticError {}

pub(super) const COMPATIBILITY_HINT: &str =
    "Check your preset configuration and ensure it is compatible with this version of Shine.";

pub(super) fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> anyhow::Result<T> {
    toml::from_slice(bytes).map_err(|error| {
        let reason = error.message();
        if reason.starts_with("unknown field ") || reason.starts_with("unknown variant ") {
            anyhow::anyhow!("{error}\n{COMPATIBILITY_HINT}")
        } else {
            error.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Metadata {
        #[serde(rename = "driver")]
        _driver: crate::runtime::SysDriverKind,
    }

    #[test]
    fn compatibility_hint_is_limited_to_unsupported_metadata() {
        for (text, count) in [
            ("drivers='x'", 1),
            ("driver='future'", 1),
            ("driver = [", 0),
            ("", 0),
        ] {
            let error = parse::<Metadata>(text.as_bytes()).unwrap_err().to_string();
            assert_eq!(error.matches(COMPATIBILITY_HINT).count(), count, "{error}");
            assert!(!error.contains("upgrade"));
        }
    }
}
