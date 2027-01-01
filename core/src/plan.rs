//! Versioned, frontend-neutral security Plan contracts.
//!
//! A Plan is a reviewable semantic description bound to captured source and
//! state snapshots. It is deliberately not an executable action IR and never
//! carries file content, environment values, secret plaintext, or raw command
//! arguments.

use crate::digest::encode_sha256 as encode_hex;
use crate::lifecycle::LifecycleOperation;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const PLAN_SCHEMA_VERSION: u32 = 4;
pub const PLAN_APPROVAL_SCHEMA_VERSION: u32 = 4;

const SNAPSHOT_HASH_DOMAIN: &[u8] = b"shine.snapshot.v1";
const PLAN_HASH_DOMAIN: &[u8] = b"shine.plan.v3";

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum FilesystemAccessV1 {
    Read,
    Write,
    Remove,
    Execute,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkScopeV1 {
    Any,
    Host(String),
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum EnvironmentSensitivityV1 {
    Plain,
    Secret,
}

/// A reviewable capability required by a planned operation.
///
/// Command permissions contain only the program identity. Arguments may be
/// derived from private inputs and therefore do not belong in this contract.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PermissionV1 {
    /// Opaque Preset code whose effects cannot be completely enumerated.
    /// This remains a review identity; it does not expose ambient inputs or
    /// replace administrator authorization.
    OpaqueCode {
        scope: OpaqueCodeScopeV1,
    },
    Filesystem {
        access: FilesystemAccessV1,
        path: String,
    },
    Network {
        scope: NetworkScopeV1,
    },
    Command {
        program: String,
    },
    Administrator,
    Environment {
        name: String,
        sensitivity: EnvironmentSensitivityV1,
    },
    System {
        capability: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        resource: Option<String>,
    },
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum OpaqueCodeScopeV1 {
    Unrestricted,
}

/// A stable, sorted, duplicate-free permission set.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(transparent)]
pub struct PermissionSetV1(BTreeSet<PermissionV1>);

impl PermissionSetV1 {
    pub fn new(permissions: impl IntoIterator<Item = PermissionV1>) -> Self {
        Self(permissions.into_iter().collect())
    }

    pub fn insert(&mut self, permission: PermissionV1) -> bool {
        self.0.insert(permission)
    }

    pub fn contains(&self, permission: &PermissionV1) -> bool {
        self.0.contains(permission)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PermissionV1> {
        self.0.iter()
    }

    fn missing_execution_contracts(&self, declared: &Self) -> Self {
        Self(
            self.0
                .difference(&declared.0)
                .filter(|permission| {
                    matches!(
                        permission,
                        PermissionV1::Environment { .. } | PermissionV1::Administrator
                    )
                })
                .cloned()
                .collect(),
        )
    }
}

impl FromIterator<PermissionV1> for PermissionSetV1 {
    fn from_iter<T: IntoIterator<Item = PermissionV1>>(iter: T) -> Self {
        Self::new(iter)
    }
}

/// Permission derivation for one complete operation.
///
/// Only declarations with executor semantics (managed environment injection and
/// administrator authorization) may be missing blockers. Other author-declared
/// capabilities are review statements and never constrain arbitrary code.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PermissionResolutionV1 {
    pub required: PermissionSetV1,
    pub missing_declarations: PermissionSetV1,
    pub uncomputable_codes: BTreeSet<String>,
}

impl PermissionResolutionV1 {
    pub fn resolve(
        required: PermissionSetV1,
        declared: &PermissionSetV1,
        uncomputable_codes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let missing_declarations = required.missing_execution_contracts(declared);
        Self {
            required,
            missing_declarations,
            uncomputable_codes: uncomputable_codes.into_iter().map(Into::into).collect(),
        }
    }

    pub fn is_satisfied(&self) -> bool {
        self.missing_declarations.is_empty() && self.uncomputable_codes.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanActionV1 {
    None,
    Create,
    Update,
    Remove,
    Execute,
    Preserve,
    Blocked,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum CodeEntryKindV2 {
    AppHook,
    AppGenerator,
    AppArtifact,
    ShellCommand,
    SysBootstrapScript,
    SysProfileCode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeTimingV2 {
    ExecuteNow,
    DeliverForLater,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeSourceV2 {
    ShineDistribution,
    ExternalOrOverlay,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeTrustStateV2 {
    Distribution,
    SnapshotTrusted,
    OperationConfirmation,
    DevelopmentTrusted,
    MissingOrStale,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeTargetRoleV2 {
    Selected,
    SharedResourceAffected,
}

/// Core-owned classification of an executable Preset entry. It describes the
/// trust boundary; it is not a sandbox or a claim about the code's full effects.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct CodeBoundaryV2 {
    pub target: String,
    pub entry_kind: CodeEntryKindV2,
    pub timing: CodeTimingV2,
    pub source: CodeSourceV2,
    pub trust: CodeTrustStateV2,
    pub unisolated: bool,
    pub target_role: CodeTargetRoleV2,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_resource: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanStepKindV1 {
    AppFileRelocation,
    AppJsonRelocation,
    AppPersonalReceiptRelocation,
    AppPersonalReceiptUpdate,
    AppMatchingReceiptUpdate,
    AppGeneratedRelocationSourceRemoval,
    AppGeneratedFileUpdate,
    AppFileRecreation,
    AppStalePrune,
    AppForcedRemoval,
    ShellSharedCodeAffected,
    SysMissingFileReceiptRemoval,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct AppJsonKeysV1 {
    /// Identity of the installed file observed for a new ownership decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_sha256: Option<String>,
    /// Settings excluded from writes, hashes and uninstall.
    pub personal: BTreeSet<String>,
    /// Newly encountered personal settings that the CLI can offer to adopt.
    pub newly_personal: BTreeSet<String>,
    pub adopted: BTreeSet<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PlanStepV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_keys: Option<Box<AppJsonKeysV1>>,
    /// A switch to whole-file copy. Names are the personal-key choices it retires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_replaces_personal_keys: Option<BTreeSet<String>>,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    pub action: PlanActionV1,
    /// Optional semantic intent, bound into approval independently of diagnostic prose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PlanStepKindV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostic_codes: Vec<String>,
}

impl PlanStepV1 {
    pub fn new(
        target: impl Into<String>,
        resource: Option<impl Into<String>>,
        action: PlanActionV1,
    ) -> Self {
        Self {
            target: target.into(),
            resource: resource.map(Into::into),
            action,
            kind: None,
            json_keys: None,
            copy_replaces_personal_keys: None,
            diagnostic_codes: Vec::new(),
        }
    }

    pub fn with_diagnostic_code(mut self, code: impl Into<String>) -> Self {
        self.diagnostic_codes.push(code.into());
        self
    }

    pub fn with_kind(mut self, kind: PlanStepKindV1) -> Self {
        self.kind = Some(kind);
        self
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanInputsV1 {
    pub preset: SnapshotDigestV1,
    pub state: SnapshotDigestV1,
}

/// A SHA-256 digest over framed snapshot observations.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SnapshotDigestV1([u8; 32]);

impl SnapshotDigestV1 {
    pub fn builder(namespace: impl AsRef<[u8]>) -> SnapshotDigestBuilderV1 {
        SnapshotDigestBuilderV1 {
            namespace: namespace.as_ref().to_vec(),
            observations: BTreeMap::new(),
        }
    }

    pub fn as_hex(&self) -> String {
        encode_hex(&self.0)
    }
}

impl fmt::Debug for SnapshotDigestV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("SnapshotDigestV1")
            .field(&self.as_hex())
            .finish()
    }
}

impl Serialize for SnapshotDigestV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.as_hex())
    }
}

impl<'de> Deserialize<'de> for SnapshotDigestV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        decode_digest(&encoded).map(Self).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SnapshotDigestError {
    DuplicateObservation(String),
}

impl fmt::Display for SnapshotDigestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateObservation(label) => {
                write!(formatter, "duplicate snapshot observation `{label}`")
            }
        }
    }
}

impl std::error::Error for SnapshotDigestError {}

/// Deterministic snapshot digest builder. Observation ordering does not affect
/// the result, while duplicate labels fail closed.
///
/// Callers must supply opaque secret handles or versions, never decrypted
/// secret plaintext.
#[derive(Debug)]
pub struct SnapshotDigestBuilderV1 {
    namespace: Vec<u8>,
    observations: BTreeMap<String, Vec<u8>>,
}

impl SnapshotDigestBuilderV1 {
    pub fn add_observation(
        &mut self,
        label: impl Into<String>,
        bytes: impl AsRef<[u8]>,
    ) -> Result<&mut Self, SnapshotDigestError> {
        let label = label.into();
        if self.observations.contains_key(&label) {
            return Err(SnapshotDigestError::DuplicateObservation(label));
        }
        self.observations.insert(label, bytes.as_ref().to_vec());
        Ok(self)
    }

    pub fn finish(self) -> SnapshotDigestV1 {
        let mut hasher = Sha256::new();
        write_frame(&mut hasher, SNAPSHOT_HASH_DOMAIN);
        write_frame(&mut hasher, &self.namespace);
        write_frame(&mut hasher, &(self.observations.len() as u64).to_be_bytes());
        for (label, bytes) in self.observations {
            write_frame(&mut hasher, label.as_bytes());
            write_frame(&mut hasher, &bytes);
        }
        SnapshotDigestV1(hasher.finalize().into())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanOperationV1 {
    Install,
    Update,
    Upgrade,
    Uninstall,
    AppRefresh,
    AppRecovery,
    ShellRecovery,
    SysRecovery,
    AppArtifactApply,
    AppArtifactRemove,
    SysInit,
    SysBootstrap,
    SysProfileEnable,
    SysProfileDisable,
}

impl PlanOperationV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Upgrade => "upgrade",
            Self::Uninstall => "uninstall",
            Self::AppRefresh => "app-refresh",
            Self::AppRecovery => "app-recovery",
            Self::ShellRecovery => "shell-recovery",
            Self::SysRecovery => "sys-recovery",
            Self::AppArtifactApply => "app-artifact-apply",
            Self::AppArtifactRemove => "app-artifact-remove",
            Self::SysInit => "sys-init",
            Self::SysBootstrap => "sys-bootstrap",
            Self::SysProfileEnable => "sys-profile-enable",
            Self::SysProfileDisable => "sys-profile-disable",
        }
    }
}

impl From<LifecycleOperation> for PlanOperationV1 {
    fn from(operation: LifecycleOperation) -> Self {
        match operation {
            LifecycleOperation::Install => Self::Install,
            LifecycleOperation::Update => Self::Update,
            LifecycleOperation::Upgrade => Self::Upgrade,
            LifecycleOperation::Uninstall => Self::Uninstall,
        }
    }
}

/// Exact permission provenance for a review section; `None` denotes shared effects.
/// This is review data, not a separate approval or execution boundary.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanPermissionScopeV1 {
    pub target: Option<String>,
    pub permissions: PermissionResolutionV1,
}

/// Core-derived presentation provenance, never an authorization shortcut.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilesystemPurposeV1 {
    UserTarget,
    Installation,
    Maintenance,
    Recovery,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FilesystemReviewGroupV1 {
    pub purpose: FilesystemPurposeV1,
    /// Canonical target or logical destination whose transaction owns these effects.
    pub target: String,
    pub permissions: PermissionSetV1,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanV1 {
    pub schema_version: u32,
    pub operation: PlanOperationV1,
    pub inputs: PlanInputsV1,
    pub steps: Vec<PlanStepV1>,
    pub permissions: PermissionResolutionV1,
    /// Optional author-provided capability statements. These are review data,
    /// not a runtime allow-list and do not satisfy arbitrary-code effects.
    #[serde(default, skip_serializing_if = "PermissionSetV1::is_empty")]
    pub author_capabilities: PermissionSetV1,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_boundaries: Vec<CodeBoundaryV2>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_analysis: Vec<crate::analysis::Binding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_scopes: Vec<PlanPermissionScopeV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filesystem_review: Vec<FilesystemReviewGroupV1>,
}

impl PlanV1 {
    pub fn new(
        operation: impl Into<PlanOperationV1>,
        inputs: PlanInputsV1,
        steps: Vec<PlanStepV1>,
        required_permissions: PermissionSetV1,
        declared_permissions: &PermissionSetV1,
        uncomputable_permission_codes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            permission_scopes: Vec::new(),
            filesystem_review: Vec::new(),
            author_capabilities: declared_permissions.clone(),
            code_boundaries: Vec::new(),
            code_analysis: Vec::new(),
            schema_version: PLAN_SCHEMA_VERSION,
            operation: operation.into(),
            inputs,
            steps,
            permissions: PermissionResolutionV1::resolve(
                required_permissions,
                declared_permissions,
                uncomputable_permission_codes,
            ),
        }
    }

    pub(crate) fn requirements_satisfied(&self) -> bool {
        self.schema_version == PLAN_SCHEMA_VERSION
            && self.permissions.is_satisfied()
            && self.code_analysis.iter().all(|e| e.scope.report.allowed)
    }

    pub fn is_ready(&self) -> bool {
        self.requirements_satisfied()
            && self
                .steps
                .iter()
                .all(|step| step.action != PlanActionV1::Blocked)
    }

    /// A fully converged upgrade needs neither approval nor an execution attempt.
    /// Preserve steps and unknown diagnostics still need their normal handling.
    pub fn is_converged_upgrade(&self) -> bool {
        self.operation == PlanOperationV1::Upgrade
            && self.is_ready()
            && self.permissions.required.is_empty()
            && self.code_boundaries.is_empty()
            && self.code_analysis.is_empty()
            && self.steps.iter().all(|step| {
                step.action == PlanActionV1::None
                    && step
                        .diagnostic_codes
                        .iter()
                        .all(|code| code == "app_manual_refresh_required")
            })
    }

    pub fn fingerprint(&self) -> Result<PlanFingerprintV1, PlanApprovalError> {
        if self.schema_version != PLAN_SCHEMA_VERSION {
            return Err(PlanApprovalError::UnsupportedPlanSchema(
                self.schema_version,
            ));
        }
        let encoded = serde_json::to_vec(self).map_err(|_| PlanApprovalError::EncodingFailed)?;
        let mut hasher = Sha256::new();
        write_frame(&mut hasher, PLAN_HASH_DOMAIN);
        write_frame(&mut hasher, &encoded);
        Ok(PlanFingerprintV1(hasher.finalize().into()))
    }
}

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlanFingerprintV1([u8; 32]);

impl PlanFingerprintV1 {
    pub fn as_hex(&self) -> String {
        encode_hex(&self.0)
    }
}

impl fmt::Debug for PlanFingerprintV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("PlanFingerprintV1")
            .field(&self.as_hex())
            .finish()
    }
}

impl Serialize for PlanFingerprintV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.as_hex())
    }
}

impl<'de> Deserialize<'de> for PlanFingerprintV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        decode_digest(&encoded).map(Self).map_err(de::Error::custom)
    }
}

/// Explicit frontend approval for one exact ready Plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanApprovalV1 {
    pub schema_version: u32,
    pub plan_fingerprint: PlanFingerprintV1,
    pub approved_permissions: PermissionSetV1,
}

impl PlanApprovalV1 {
    pub fn for_reviewed_plan(plan: &PlanV1) -> Result<Self, PlanApprovalError> {
        if !plan.is_ready() {
            return Err(if plan.schema_version != PLAN_SCHEMA_VERSION {
                PlanApprovalError::UnsupportedPlanSchema(plan.schema_version)
            } else {
                PlanApprovalError::PlanNotReady
            });
        }
        Ok(Self {
            schema_version: PLAN_APPROVAL_SCHEMA_VERSION,
            plan_fingerprint: plan.fingerprint()?,
            approved_permissions: plan.permissions.required.clone(),
        })
    }

    pub fn validate(&self, plan: &PlanV1) -> Result<(), PlanApprovalError> {
        if self.schema_version != PLAN_APPROVAL_SCHEMA_VERSION {
            return Err(PlanApprovalError::UnsupportedApprovalSchema(
                self.schema_version,
            ));
        }
        if !plan.is_ready() {
            return Err(if plan.schema_version != PLAN_SCHEMA_VERSION {
                PlanApprovalError::UnsupportedPlanSchema(plan.schema_version)
            } else {
                PlanApprovalError::PlanNotReady
            });
        }
        if self.approved_permissions != plan.permissions.required {
            return Err(PlanApprovalError::PermissionSetChanged);
        }
        if self.plan_fingerprint != plan.fingerprint()? {
            return Err(PlanApprovalError::PlanChanged);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanApprovalError {
    PlanNotReady,
    UnsupportedPlanSchema(u32),
    UnsupportedApprovalSchema(u32),
    PermissionSetChanged,
    PlanChanged,
    EncodingFailed,
}

impl fmt::Display for PlanApprovalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlanNotReady => write!(formatter, "the Plan is blocked and cannot be approved"),
            Self::UnsupportedPlanSchema(version) => {
                write!(formatter, "unsupported Plan schema version {version}")
            }
            Self::UnsupportedApprovalSchema(version) => {
                write!(
                    formatter,
                    "unsupported Plan approval schema version {version}"
                )
            }
            Self::PermissionSetChanged => {
                write!(formatter, "the Plan permission set changed after approval")
            }
            Self::PlanChanged => write!(formatter, "the Plan changed after approval"),
            Self::EncodingFailed => write!(formatter, "the Plan could not be fingerprinted"),
        }
    }
}

impl std::error::Error for PlanApprovalError {}

fn write_frame(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn decode_digest(encoded: &str) -> Result<[u8; 32], &'static str> {
    if encoded.len() != 64 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("expected a 64-character SHA-256 digest");
    }
    if encoded.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err("SHA-256 digest must use lowercase hexadecimal");
    }
    let mut decoded = [0_u8; 32];
    for (index, pair) in encoded.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let high = hex_value(pair[0]);
        let low = hex_value(pair[1]);
        decoded[index] = (high << 4) | low;
    }
    Ok(decoded)
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => unreachable!("digest was validated before decoding"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(namespace: &str, label: &str, bytes: &[u8]) -> SnapshotDigestV1 {
        let mut builder = SnapshotDigestV1::builder(namespace);
        builder.add_observation(label, bytes).unwrap();
        builder.finish()
    }

    fn filesystem_permission(path: &str) -> PermissionV1 {
        PermissionV1::Filesystem {
            access: FilesystemAccessV1::Write,
            path: path.to_string(),
        }
    }

    fn ready_plan() -> PlanV1 {
        let required = PermissionSetV1::new([
            filesystem_permission("~/.config/demo/config.toml"),
            PermissionV1::Environment {
                name: "DEMO_TOKEN".to_string(),
                sensitivity: EnvironmentSensitivityV1::Secret,
            },
        ]);
        PlanV1::new(
            LifecycleOperation::Install,
            PlanInputsV1 {
                preset: digest("preset", "app/demo/shine.toml", b"preset-content"),
                state: digest("state", "app-manifest.toml", b"state-content"),
            },
            vec![PlanStepV1::new(
                "app/demo",
                Some("config.toml"),
                PlanActionV1::Create,
            )],
            required.clone(),
            &required,
            std::iter::empty::<String>(),
        )
    }

    #[test]
    fn upgrade_convergence_requires_a_complete_effect_free_plan() {
        let mut plan = ready_plan();
        plan.operation = PlanOperationV1::Upgrade;
        plan.steps = vec![PlanStepV1::new(
            "shell/demo/tool",
            None::<String>,
            PlanActionV1::None,
        )];
        plan.permissions = PermissionResolutionV1::resolve(
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        assert!(plan.is_converged_upgrade());
        let unchanged = plan.clone();
        for action in [
            PlanActionV1::Create,
            PlanActionV1::Update,
            PlanActionV1::Remove,
            PlanActionV1::Execute,
            PlanActionV1::Preserve,
            PlanActionV1::Blocked,
        ] {
            plan = unchanged.clone();
            plan.steps[0].action = action;
            assert!(!plan.is_converged_upgrade(), "{action:?}");
        }
        plan = unchanged.clone();
        plan.steps[0]
            .diagnostic_codes
            .push("app_manual_refresh_required".into());
        assert!(plan.is_converged_upgrade());
        plan.steps[0].diagnostic_codes.push("unknown_notice".into());
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        let permission = PermissionSetV1::new([PermissionV1::Administrator]);
        plan.permissions = PermissionResolutionV1::resolve(
            permission.clone(),
            &permission,
            std::iter::empty::<String>(),
        );
        assert!(plan.is_ready());
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        plan.permissions
            .uncomputable_codes
            .insert("unknown_effect".into());
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        plan.permissions.missing_declarations = PermissionSetV1::new([PermissionV1::Administrator]);
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        plan.operation = PlanOperationV1::Install;
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        plan.schema_version += 1;
        assert!(!plan.is_converged_upgrade());
        plan = unchanged.clone();
        plan.code_analysis.push(crate::analysis::Binding {
            identity: "analysis-identity".into(),
            scope: crate::analysis::Scope {
                target: "app/demo".into(),
                entry: "post-upgrade".into(),
                script: Some("hook.ts".into()),
                report: crate::analysis::Report {
                    analyzer_version: crate::analysis::ANALYZER_VERSION.into(),
                    schema_version: crate::analysis::SCHEMA_VERSION,
                    rule_version: crate::analysis::RULE_VERSION,
                    files: vec!["hook.ts".into()],
                    diagnostics: vec![],
                    allowed: true,
                },
            },
        });
        assert!(plan.is_ready());
        assert!(!plan.is_converged_upgrade());
        plan = unchanged;
        plan.code_boundaries.push(CodeBoundaryV2 {
            target: "shell/demo/tool".into(),
            entry_kind: CodeEntryKindV2::ShellCommand,
            timing: CodeTimingV2::DeliverForLater,
            source: CodeSourceV2::ShineDistribution,
            trust: CodeTrustStateV2::Distribution,
            unisolated: true,
            target_role: CodeTargetRoleV2::Selected,
            shared_resource: None,
        });
        assert!(!plan.is_converged_upgrade());
    }

    #[test]
    fn permission_sets_are_sorted_deduplicated_and_spellings_are_stable() {
        let write = filesystem_permission("~/.config/demo/config.toml");
        let permissions = PermissionSetV1::new([
            PermissionV1::Network {
                scope: NetworkScopeV1::Any,
            },
            write.clone(),
            write,
            PermissionV1::Administrator,
        ]);

        assert_eq!(permissions.iter().count(), 3);
        let encoded = serde_json::to_string(&permissions).unwrap();
        assert!(encoded.contains("\"kind\":\"filesystem\""));
        assert!(encoded.contains("\"access\":\"write\""));
        assert!(encoded.contains("\"kind\":\"network\""));
        assert!(encoded.contains("\"kind\":\"administrator\""));
    }

    #[test]
    fn descriptive_capability_gaps_do_not_block_but_uncomputable_contracts_fail_closed() {
        let required = PermissionSetV1::new([filesystem_permission("~/.config/demo")]);
        let resolution = PermissionResolutionV1::resolve(
            required.clone(),
            &PermissionSetV1::default(),
            ["permission_command_uncomputable"],
        );

        assert!(resolution.missing_declarations.is_empty());
        assert_eq!(
            resolution.uncomputable_codes,
            BTreeSet::from(["permission_command_uncomputable".to_string()])
        );
        assert!(!resolution.is_satisfied());
    }

    #[test]
    fn only_environment_and_administrator_declarations_are_execution_contracts() {
        let opaque = PermissionV1::OpaqueCode {
            scope: OpaqueCodeScopeV1::Unrestricted,
        };
        let secret_env = PermissionV1::Environment {
            name: "TOKEN".to_string(),
            sensitivity: EnvironmentSensitivityV1::Secret,
        };
        let required = PermissionSetV1::new([
            opaque.clone(),
            PermissionV1::Command {
                program: "arbitrary-tool".to_string(),
            },
            filesystem_permission("~/.outside"),
            secret_env.clone(),
            PermissionV1::Administrator,
        ]);
        let resolution = PermissionResolutionV1::resolve(
            required,
            &PermissionSetV1::new([opaque]),
            std::iter::empty::<String>(),
        );

        let missing = resolution.missing_declarations;
        assert_eq!(missing.iter().count(), 2);
        for permission in [secret_env, PermissionV1::Administrator] {
            assert!(missing.contains(&permission), "{permission:?}");
        }
    }

    #[test]
    fn blocked_or_unresolved_plans_cannot_be_approved() {
        let mut blocked = ready_plan();
        blocked.steps[0].action = PlanActionV1::Blocked;
        assert_eq!(
            PlanApprovalV1::for_reviewed_plan(&blocked),
            Err(PlanApprovalError::PlanNotReady)
        );

        let mut unresolved = ready_plan();
        unresolved
            .permissions
            .uncomputable_codes
            .insert("permission_network_uncomputable".to_string());
        assert_eq!(
            PlanApprovalV1::for_reviewed_plan(&unresolved),
            Err(PlanApprovalError::PlanNotReady)
        );
    }

    #[track_caller]
    fn assert_plan_changed(approval: &PlanApprovalV1, changed: &PlanV1) {
        assert_eq!(
            approval.validate(changed),
            Err(PlanApprovalError::PlanChanged)
        );
    }

    #[test]
    fn approval_binds_filesystem_review_purpose_and_target() {
        let mut plan = ready_plan();
        plan.filesystem_review.push(FilesystemReviewGroupV1 {
            purpose: FilesystemPurposeV1::UserTarget,
            target: "app/demo".into(),
            permissions: PermissionSetV1::new([filesystem_permission(
                "~/.config/demo/config.toml",
            )]),
        });
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let required = plan.permissions.required.clone();
        let mut changed = plan.clone();
        changed.filesystem_review[0].purpose = FilesystemPurposeV1::Maintenance;
        assert_plan_changed(&approval, &changed);
        changed = plan.clone();
        changed.filesystem_review[0].target = "app/other".into();
        assert_plan_changed(&approval, &changed);
        assert_eq!(changed.permissions.required, required);
        changed.filesystem_review.clear();
        assert_plan_changed(&approval, &changed);
    }

    #[test]
    fn approval_binds_inputs_steps_and_exact_permissions() {
        let plan = ready_plan();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        assert_eq!(approval.validate(&plan), Ok(()));

        let mut changed_preset = plan.clone();
        changed_preset.inputs.preset = digest("preset", "app/demo/shine.toml", b"changed");
        assert_plan_changed(&approval, &changed_preset);

        let mut changed_state = plan.clone();
        changed_state.inputs.state = digest("state", "app-manifest.toml", b"changed");
        assert_plan_changed(&approval, &changed_state);

        let mut changed_step = plan.clone();
        changed_step.steps[0].action = PlanActionV1::Update;
        assert_plan_changed(&approval, &changed_step);

        let mut expanded = plan.clone();
        expanded.permissions.required.insert(PermissionV1::Command {
            program: "demo-helper".to_string(),
        });
        assert_eq!(
            approval.validate(&expanded),
            Err(PlanApprovalError::PermissionSetChanged)
        );
    }

    #[test]
    fn approval_binds_typed_step_intent_and_accepts_legacy_steps() {
        let mut plan = ready_plan();
        let legacy_json = serde_json::to_string(&plan).unwrap();
        let legacy: PlanV1 = serde_json::from_str(&legacy_json).unwrap();
        assert_eq!(legacy.steps[0].kind, None);
        assert_eq!(legacy, plan);

        plan.steps[0].kind = Some(PlanStepKindV1::AppFileRelocation);
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let decoded: PlanV1 = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(approval.validate(&decoded), Ok(()));
        for changed_kind in [None, Some(PlanStepKindV1::AppJsonRelocation)] {
            let mut changed = plan.clone();
            changed.steps[0].kind = changed_kind;
            assert_plan_changed(&approval, &changed);
        }
    }

    #[test]
    fn plan_and_approval_serialization_are_versioned_and_safe() {
        let plan = ready_plan();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let plan_json = serde_json::to_string(&plan).unwrap();
        let approval_toml = toml::to_string(&approval).unwrap();

        assert!(plan_json.contains("\"schema_version\":4"));
        assert!(plan_json.contains("\"operation\":\"install\""));
        assert!(plan_json.contains("\"action\":\"create\""));
        assert!(approval_toml.contains("schema_version = 4"));
        assert!(approval_toml.contains("plan_fingerprint = \""));
        for private in [
            "preset-content",
            "state-content",
            "secret-plaintext",
            "--token",
            "/private/source/checkout",
        ] {
            assert!(!plan_json.contains(private));
            assert!(!approval_toml.contains(private));
        }
    }

    #[test]
    fn specialized_operation_spelling_is_stable() {
        for (operation, spelling) in [
            (PlanOperationV1::AppRefresh, "app-refresh"),
            (PlanOperationV1::AppRecovery, "app-recovery"),
            (PlanOperationV1::ShellRecovery, "shell-recovery"),
            (PlanOperationV1::SysRecovery, "sys-recovery"),
            (PlanOperationV1::AppArtifactApply, "app-artifact-apply"),
            (PlanOperationV1::AppArtifactRemove, "app-artifact-remove"),
            (PlanOperationV1::SysInit, "sys-init"),
            (PlanOperationV1::SysBootstrap, "sys-bootstrap"),
            (PlanOperationV1::SysProfileEnable, "sys-profile-enable"),
            (PlanOperationV1::SysProfileDisable, "sys-profile-disable"),
        ] {
            let plan = PlanV1::new(
                operation,
                PlanInputsV1 {
                    preset: digest("preset", "sys/demo/shine.toml", b"preset"),
                    state: digest("state", "sys/demo", b"state"),
                },
                Vec::new(),
                PermissionSetV1::default(),
                &PermissionSetV1::default(),
                std::iter::empty::<String>(),
            );
            assert!(
                serde_json::to_string(&plan)
                    .unwrap()
                    .contains(&format!("\"operation\":\"{spelling}\""))
            );
        }
    }

    #[test]
    fn snapshot_digest_is_order_independent_and_rejects_duplicate_labels() {
        let mut first = SnapshotDigestV1::builder("state");
        first.add_observation("b", b"two").unwrap();
        first.add_observation("a", b"one").unwrap();

        let mut second = SnapshotDigestV1::builder("state");
        second.add_observation("a", b"one").unwrap();
        second.add_observation("b", b"two").unwrap();

        assert_eq!(first.finish(), second.finish());

        let mut duplicate = SnapshotDigestV1::builder("state");
        duplicate.add_observation("manifest", b"one").unwrap();
        assert_eq!(
            duplicate.add_observation("manifest", b"two").unwrap_err(),
            SnapshotDigestError::DuplicateObservation("manifest".to_string())
        );
    }

    #[test]
    fn digest_deserialization_rejects_noncanonical_values() {
        let digest = digest("state", "manifest", b"content");
        let encoded = serde_json::to_string(&digest).unwrap();
        assert_eq!(
            serde_json::from_str::<SnapshotDigestV1>(&encoded).unwrap(),
            digest
        );
        assert!(serde_json::from_str::<SnapshotDigestV1>("\"ABC\"").is_err());
        for invalid in [
            digest.as_hex().to_uppercase(),
            "0".repeat(63),
            "0".repeat(65),
            "g".repeat(64),
        ] {
            let json = serde_json::to_string(&invalid).unwrap();
            assert!(serde_json::from_str::<SnapshotDigestV1>(&json).is_err());
            assert!(serde_json::from_str::<PlanFingerprintV1>(&json).is_err());
        }
    }

    #[test]
    fn sha256_protocol_vectors_remain_stable() {
        let mut snapshot = SnapshotDigestV1::builder("state:compatibility");
        snapshot.add_observation("z", b"\0\xff").unwrap();
        snapshot.add_observation("a", b"").unwrap();
        assert_eq!(
            snapshot.finish().as_hex(),
            "6a7051cb4d0b13a49ee7ccecf991f1ecd4ffb172852db68ecabe10cdd2bbc961"
        );
        assert_eq!(
            ready_plan().fingerprint().unwrap().as_hex(),
            "22aa80c1db9a7bac47d12e3d86814432ac7be2194abcdfcca480de312078d732"
        );
    }
}
