use super::{AppCategory, AppFile, ShellCategory, ShellFile};
use crate::install::AppEntry;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum InspectionFileStatus {
    NotInstalled,
    UpToDate,
    UpdateAvail,
    GeneratorNotEvaluated,
    GeneratorEvaluationFailed,
    GeneratorTrustRequired,
    Partial,
    UserModified,
    Missing,
    DestinationConflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InspectionChange {
    ContentChanged,
    SourceRelocated {
        from: PathBuf,
        to: PathBuf,
    },
    DestinationRelocated {
        from: PathBuf,
        to: PathBuf,
    },
    NewFile {
        destination: PathBuf,
    },
    DeploymentChanged {
        field: &'static str,
        from: String,
        to: String,
    },
    CommandEntryMissing {
        path: PathBuf,
    },
    CommandEntryOutdated {
        path: PathBuf,
    },
    ManifestEntryMissing {
        target: String,
    },
}

impl InspectionChange {
    pub fn includes_content(changes: &[Self]) -> bool {
        changes.contains(&Self::ContentChanged)
    }
}

/// Local reasons to withhold category-wide install advice, even for a single-file query.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppInstallBlocker {
    Destination,
    MissingTrigger { source: PathBuf, key: String },
}

/// Local-only advice. Paths and input names stay out of the serialized report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManualGeneratorGuidance {
    Install,
    InstallBlocked(AppInstallBlocker),
    Refresh,
    RefreshBlocked(&'static str),
    ReceiptRelocation { from: PathBuf, to: PathBuf },
    DestinationChanged { from: PathBuf, to: PathBuf },
    MissingTrigger,
}

#[derive(Clone, Debug)]
pub struct AppFileInspection {
    pub category: AppCategory,
    pub file: AppFile,
    /// Local preset source (the ciphertext for a managed secret), for trusted CLI output.
    pub source_path: PathBuf,
    pub destination: Option<PathBuf>,
    pub status: InspectionFileStatus,
    pub category_install_blocked: bool,
    pub manual: Option<ManualGeneratorGuidance>,
    /// Local-only secret state. Never carries plaintext or fingerprints.
    pub secret: Option<super::secret_files::SecretFileState>,
    pub manifest_entry: Option<AppEntry>,
    pub desired_content: Option<Vec<u8>>,
    pub current_content: Option<Vec<u8>>,
    pub changes: Vec<InspectionChange>,
    pub code_analysis: Option<crate::analysis::Scope>,
    /// Non-embedded layers contributing effective files to the blocked generator's category.
    pub generator_trust_sources: std::collections::BTreeSet<super::PresetSourceKind>,
    pub assessment_error: Option<String>,
    pub assessment_diagnostic: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct ShellFileInspection {
    pub category: ShellCategory,
    pub file: ShellFile,
    pub source_path: PathBuf,
    pub installed_source_path: PathBuf,
    pub rendered_path: PathBuf,
    pub link_path: PathBuf,
    pub link_target: Option<PathBuf>,
    pub desired_content: Option<Vec<u8>>,
    pub current_content: Option<Vec<u8>>,
    pub status: InspectionFileStatus,
    pub status_text: &'static str,
    pub installed: bool,
    pub link_conflict: bool,
    pub preset_missing: bool,
    pub changes: Vec<InspectionChange>,
}

/// Local-only category snapshot differences, never part of a serialized frontend report.
#[derive(Debug)]
pub struct ShellSnapshotFileInspection {
    pub relative_path: PathBuf,
    pub current_content: Option<Vec<u8>>,
    pub desired_content: Option<Vec<u8>>,
    pub current_executable: Option<bool>,
    pub desired_executable: Option<bool>,
}

/// Validated local journal observation. Raw journal content never leaves its owning domain.
pub(crate) struct JournalInspection {
    pub operation_id: String,
    pub prepared_actions: u64,
    pub applied_actions: u64,
    pub receipt_committed_actions: u64,
    pub recovery_plan: crate::plan::PlanV1,
}

/// Only a missing directory entry establishes absence. A dangling link or a
/// journal that disappears between metadata and read needs another inspection.
pub(super) async fn read_journal(
    host: &impl super::FileSystemObservationHost,
    path: &std::path::Path,
) -> anyhow::Result<Option<Vec<u8>>> {
    match host.metadata(path).await {
        Err(error) if error.is_not_found() => return Ok(None),
        Err(error) => return Err(error.into_anyhow("inspecting operation journal")),
        Ok(meta) => anyhow::ensure!(
            meta.kind == super::FileKind::File,
            "expected a regular operation journal"
        ),
    }
    host.read(path)
        .await
        .map(Some)
        .map_err(|error| error.into_anyhow("reading operation journal"))
}

/// Readers retain their parser errors. Recovery and ownership diagnostics must
/// drop the source-bearing TOML cause while preserving I/O and schema errors.
pub(super) fn manifest_diagnostic(
    domain: &'static str,
) -> impl FnOnce(anyhow::Error) -> anyhow::Error {
    move |error| {
        if error.is::<toml::de::Error>() {
            anyhow::anyhow!("failed to parse {domain} manifest (contents omitted)")
        } else {
            error
        }
    }
}

/// Keep the original receipts alongside the Plan that used their raw bytes.
pub(super) struct RecoverySnapshot<M> {
    pub plan: crate::plan::PlanV1,
    pub manifest: M,
    pub manifest_bytes: Option<Vec<u8>>,
}

impl<M> RecoverySnapshot<M> {
    /// A later read can stop recovery, but cannot supply new actions or receipts.
    pub(super) async fn into_verified_manifest(
        self,
        host: &impl super::FileSystemObservationHost,
        journal_path: &std::path::Path,
        journal_bytes: &[u8],
        manifest_path: &std::path::Path,
    ) -> anyhow::Result<M> {
        let current = match host.read(manifest_path).await {
            Ok(bytes) => Some(bytes),
            Err(error) if error.is_not_found() => None,
            Err(error) => return Err(error.into_anyhow("rechecking recovery manifest")),
        };
        anyhow::ensure!(
            current == self.manifest_bytes
                && read_journal(host, journal_path).await?.as_deref() == Some(journal_bytes),
            crate::plan::PlanApprovalError::PlanChanged
        );
        Ok(self.manifest)
    }
}
