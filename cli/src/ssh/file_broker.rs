//! Bounded binary-file release over the existing authenticated control channel.
use super::protocol;
use crate::env::broker::{self, PolicyStore};
use crate::output::escape_controls;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
pub use shine_core::runtime::secret_files::FileReleaseRequest;
use shine_core::runtime::secret_files::{MAX_FILE, MAX_TOTAL};
use tokio::io::{AsyncRead, AsyncWrite};
use zeroize::Zeroizing;

const CHUNK: usize = 256 * 1024;
pub const MAX_REQUEST: usize = 192 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FilePolicy {
    pub name: String,
    pub ssh_target: String,
    /// Canonical JSON containing source hashes and exact public release facts.
    pub descriptor: String,
}

pub(super) enum FilePolicyAction<'a> {
    Add(&'a str),
    Enroll,
    Update(&'a str),
}

pub(super) struct FilePolicyChange<'a> {
    candidate: FilePolicy,
    previous: Option<&'a FilePolicy>,
}

impl<'a> FilePolicyChange<'a> {
    pub(super) fn plan(
        store: &'a PolicyStore,
        action: FilePolicyAction<'_>,
        target: &str,
        descriptor: String,
    ) -> Result<Self> {
        use FilePolicyAction::*;
        broker::validate_wire_string(target, "SSH target")?;
        ensure!(!target.trim().is_empty(), "empty SSH target");
        let name = match action {
            Add(name) | Update(name) => name.to_owned(),
            Enroll => {
                // Recognize existing bindings, including names generated before host scoping.
                if let Some(policy) = store
                    .file_policies
                    .iter()
                    .find(|p| p.ssh_target == target && p.descriptor == descriptor)
                {
                    policy.name.clone()
                } else {
                    let key = serde_json::to_vec(&("shine-file-policy-v1", target, &descriptor))?;
                    format!("files-{}", &broker::sha256(&key)[..16])
                }
            }
        };
        let previous = store.file_policies.iter().find(|p| p.name == name);
        if let Some(old) = previous {
            ensure!(
                old.ssh_target == target,
                "file policy {name} is bound to SSH target {}, requested {}. Use a separate policy for each target",
                escape_controls(&old.ssh_target),
                escape_controls(target)
            );
            ensure!(
                matches!(action, Update(_)) || old.descriptor == descriptor,
                "file policy {name} already exists. Update it explicitly or use a different name"
            );
        } else {
            ensure!(
                !matches!(action, Update(_)),
                "file policy to update does not exist"
            );
            ensure!(
                !store.policies.iter().any(|p| p.name == name),
                "policy name already in use"
            );
        }
        Ok(Self {
            candidate: FilePolicy {
                name,
                ssh_target: target.to_owned(),
                descriptor,
            },
            previous,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.candidate.name
    }

    pub(super) fn is_current(&self) -> bool {
        self.previous == Some(&self.candidate)
    }

    pub(super) async fn already_enrolled(&self, config: &crate::config::Config) -> Result<bool> {
        // The session snapshot predates any earlier enrollment in this session.
        // Only the live record can confirm a no-op. A write still needs the frozen preimage.
        let store = broker::load_store(config)
            .await
            .context("could not recheck local file enrollment")?;
        let current = store.file_policies.iter().find(|p| p.name == self.name());
        if current == Some(&self.candidate) {
            return Ok(true);
        }
        ensure!(
            current == self.previous,
            "file policy changed during this session. Reconnect and review it again"
        );
        Ok(false)
    }

    pub(super) fn review(&self) -> Result<String> {
        let candidate: serde_json::Value = serde_json::from_str(&self.candidate.descriptor)?;
        let action = if self.previous.is_some() {
            "Update"
        } else {
            "Create"
        };
        let mut review = format!(
            "{action} file policy {}\nSSH target: {}\nFile release:\n{}",
            self.name(),
            escape_controls(&self.candidate.ssh_target),
            serde_json::to_string_pretty(&candidate)?
        );
        if let Some(old) = self.previous {
            review.push_str("\nChanges:\n");
            review.push_str(&file_policy_diff(
                &serde_json::from_str(&old.descriptor)?,
                &candidate,
            )?);
        }
        Ok(review)
    }

    pub(super) async fn apply(self, config: &crate::config::Config) -> Result<String> {
        let write = broker::store::lock_store(config).await?;
        let mut store = broker::load_store(config).await?;
        let current = store
            .file_policies
            .iter_mut()
            .find(|p| p.name == self.name());
        ensure!(
            current.as_deref() == self.previous,
            "file policy changed after review"
        );
        let name = self.candidate.name.clone();
        if let Some(current) = current {
            *current = self.candidate;
        } else {
            store.file_policies.push(self.candidate);
        }
        store.version = 2;
        broker::store::write_store(write.output(), &store).await?;
        Ok(name)
    }
}

fn file_policy_diff(old: &serde_json::Value, new: &serde_json::Value) -> Result<String> {
    Ok(crate::output::unified_text_diff(
        &serde_json::to_string_pretty(old)?,
        &serde_json::to_string_pretty(new)?,
        None,
    ))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chunk {
    nonce: String,
    index: usize,
    offset: usize,
    length: usize,
    #[serde(
        serialize_with = "serialize_chunk_data",
        deserialize_with = "deserialize_chunk_data"
    )]
    data: Zeroizing<String>,
}
fn serialize_chunk_data<S: serde::Serializer>(
    data: &Zeroizing<String>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(data)
}
fn deserialize_chunk_data<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

pub async fn send_blob<W: AsyncWrite + Unpin>(
    writer: &mut W,
    nonce: &str,
    index: usize,
    bytes: &[u8],
) -> Result<()> {
    if bytes.is_empty() {
        return protocol::write_message(
            writer,
            &Chunk {
                nonce: nonce.into(),
                index,
                offset: 0,
                length: 0,
                data: Zeroizing::new(String::new()),
            },
        )
        .await;
    }
    for (i, part) in bytes.chunks(CHUNK).enumerate() {
        protocol::write_message(
            writer,
            &Chunk {
                nonce: nonce.into(),
                index,
                offset: i * CHUNK,
                length: bytes.len(),
                data: Zeroizing::new(BASE64.encode(part)),
            },
        )
        .await?;
    }
    Ok(())
}

pub async fn receive_blob<R: AsyncRead + Unpin>(
    reader: &mut R,
    nonce: &str,
    index: usize,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    let mut length = None;
    loop {
        let chunk: Chunk = tokio::time::timeout(
            std::time::Duration::from_secs(300),
            protocol::read_message(reader),
        )
        .await
        .context("file broker timed out")??;
        ensure!(
            chunk.nonce == nonce && chunk.index == index && chunk.offset == bytes.len(),
            "file broker chunk association/order mismatch"
        );
        ensure!(
            chunk.length <= limit && chunk.data.len() <= CHUNK.div_ceil(3) * 4,
            "file broker size limit exceeded"
        );
        ensure!(
            length.is_none_or(|l| l == chunk.length),
            "file broker length changed"
        );
        length = Some(chunk.length);
        let mut decoded = Zeroizing::new(Vec::new());
        BASE64
            .decode_vec(chunk.data.as_bytes(), &mut decoded)
            .context("invalid file broker encoding")?;
        ensure!(
            decoded.len() <= CHUNK && decoded.len() <= chunk.length - bytes.len(),
            "invalid file broker chunk length"
        );
        ensure!(
            !decoded.is_empty() || chunk.length == 0,
            "empty intermediate file broker chunk"
        );
        bytes.extend_from_slice(&decoded);
        if bytes.len() == chunk.length {
            return Ok(bytes);
        }
    }
}

pub async fn decrypt(
    config: &crate::config::Config,
    request: &FileReleaseRequest,
) -> Result<Vec<Zeroizing<Vec<u8>>>> {
    let mappings = request.released_mappings()?;
    let mut config = config.clone();
    for cipher in request.ciphertexts.values() {
        crate::secret::validate_file_ciphertext(cipher)?;
    }
    crate::secret::review_identities(
        &config,
        mappings
            .iter()
            .map(|m| request.ciphertexts[&m.source].as_str()),
    )?;
    if mappings
        .iter()
        .any(|m| request.ciphertexts[&m.source].starts_with("hybrid:"))
        && config.hybrid_decrypt_backend.is_none()
    {
        let backend = crate::secret::hybrid::select(&config.decryption_identities()?, None).await?;
        config.hybrid_decrypt_backend = Some(
            match backend {
                crate::secret::BackendKind::Gpg => "gpg",
                _ => "age",
            }
            .into(),
        );
    }
    let mut total = 0;
    let mut result = Vec::new();
    for mapping in mappings {
        let bytes = crate::secret::decrypt_bytes(
            &request.ciphertexts[&mapping.source],
            &config,
            MAX_FILE.min(MAX_TOTAL - total),
        )
        .await
        .map_err(|_| anyhow::anyhow!("file decryption failed or was cancelled"))?;
        total += bytes.len();
        ensure!(total <= MAX_TOTAL, "plaintext total limit exceeded");
        result.push(bytes);
    }
    Ok(result)
}

#[cfg(unix)]
pub async fn request(
    request: FileReleaseRequest,
    describe: bool,
) -> Result<Vec<Zeroizing<Vec<u8>>>> {
    super::remote_client::request_files(request, describe).await
}
#[cfg(not(unix))]
pub async fn request(_: FileReleaseRequest, _: bool) -> Result<Vec<Zeroizing<Vec<u8>>>> {
    anyhow::bail!("file broker requires a POSIX remote")
}

pub async fn enabled() -> Result<bool> {
    if !super::broker_session_available() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        super::remote_client::file_broker_enabled().await
    }
    #[cfg(not(unix))]
    {
        Ok(false)
    }
}

pub fn descriptor(request: &FileReleaseRequest) -> Result<String> {
    Ok(serde_json::to_string(&request.descriptor()?)?)
}

pub async fn describe(
    config: &crate::config::Config,
    workspace: Option<&std::path::Path>,
    mode: &str,
    groups: &[String],
    app: Option<&str>,
    operation: Option<&str>,
) -> Result<()> {
    let request = capture(config, workspace, mode, groups, app, operation, None).await?;
    if super::broker_session_available() {
        self::request(request, true).await?;
    } else {
        println!("{}", serde_json::to_string_pretty(&request.descriptor()?)?);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn capture(
    config: &crate::config::Config,
    workspace: Option<&std::path::Path>,
    mode: &str,
    groups: &[String],
    app: Option<&str>,
    operation: Option<&str>,
    remote: Option<&str>,
) -> Result<FileReleaseRequest> {
    if let Some(category) = app {
        use shine_core::runtime::{CoreRuntime, RealHost, RuntimePlatform};
        let runtime = crate::core_runtime::from_config(config).await?;
        let platforms = if remote.is_some() {
            vec![RuntimePlatform::Linux, RuntimePlatform::Macos]
        } else {
            vec![runtime.context().platform]
        };
        let mut candidates = Vec::new();
        for platform in platforms {
            let mut context = runtime.context().clone();
            context.platform = platform;
            let runtime = CoreRuntime::new(RealHost, context, runtime.presets().clone());
            for category in runtime.app_categories(Some(category))? {
                for request in
                    runtime.app_file_release_requests(&category, operation.unwrap_or("install"))?
                {
                    if request.mode == mode
                        && request
                            .groups
                            .iter()
                            .collect::<std::collections::BTreeSet<_>>()
                            == groups.iter().collect()
                        && remote.is_none_or(|p| p == request.workspace_path)
                        && !candidates.contains(&request)
                    {
                        candidates.push(request);
                    }
                }
            }
        }
        ensure!(
            candidates.len() == 1,
            "file policy requires one matching App declaration and remote workspace"
        );
        let request = candidates.remove(0);
        if let Some(path) = workspace {
            ensure!(
                std::fs::read(path)? == request.workspace_contents.as_bytes(),
                "local workspace differs from the effective App snapshot"
            );
        }
        return Ok(request);
    }
    ensure!(
        operation.is_none_or(|s| s == "export"),
        "install/upgrade file policies require --app"
    );
    let mut request =
        crate::env::workspace::file_groups::capture_release(workspace, mode, groups).await?;
    if let Some(remote) = remote {
        request.workspace_path = remote.into();
    }
    request.mappings()?;
    Ok(request)
}

pub async fn save_policy(
    config: &crate::config::Config,
    input: &crate::commands::EnvBrokerPolicyInput,
    update: bool,
) -> Result<()> {
    ensure!(
        !input.name.is_empty()
            && input
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "invalid file policy name"
    );
    ensure!(
        input.command.is_empty(),
        "file policies bind a typed operation; do not supply a child command"
    );
    let remote = input
        .remote_workspace
        .as_deref()
        .context("file policies require --remote-workspace")?;
    let request = capture(
        config,
        Some(&input.workspace),
        &input.mode,
        &input.file_groups,
        input.app.as_deref(),
        input.operation.as_deref(),
        Some(remote),
    )
    .await?;
    let original = broker::load_store(config).await?;
    ensure!(
        original.version == 2 || input.migrate_file_policy,
        "adding file policies requires --migrate-file-policy to explicitly migrate the store to version 2"
    );
    let action = if update {
        FilePolicyAction::Update(&input.name)
    } else {
        FilePolicyAction::Add(&input.name)
    };
    let change =
        FilePolicyChange::plan(&original, action, &input.ssh_target, descriptor(&request)?)?;
    if change.is_current() {
        println!("file policy {} is current", change.name());
        return Ok(());
    }
    if update {
        for line in change.review()?.split('\n') {
            eprintln!("{}", escape_controls(line));
        }
        ensure!(
            dialoguer::Confirm::new()
                .with_prompt("Apply this file policy update?")
                .default(false)
                .interact()?,
            "file policy update cancelled"
        );
    }
    let name = change.apply(config).await?;
    println!("saved file policy {name}");
    Ok(())
}

pub fn policy_matches(policy: &str, request: &str) -> bool {
    let (Ok(mut policy), Ok(mut request)) = (
        serde_json::from_str::<serde_json::Value>(policy),
        serde_json::from_str::<serde_json::Value>(request),
    ) else {
        return false;
    };
    let (Some(policy_release), Some(request_release)) = (
        policy.get("release").and_then(|v| v.as_array()).cloned(),
        request.get("release").and_then(|v| v.as_array()).cloned(),
    ) else {
        return false;
    };
    if request_release.is_empty() || !request_release.iter().all(|r| policy_release.contains(r)) {
        return false;
    }
    if let Some(p) = policy.as_object_mut() {
        p.remove("release");
    }
    if let Some(r) = request.as_object_mut() {
        r.remove("release");
    }
    policy == request
}

#[allow(clippy::too_many_arguments)]
pub async fn diff_policy(
    config: &crate::config::Config,
    name: &str,
    workspace: &std::path::Path,
    mode: &str,
    groups: &[String],
    app: Option<&str>,
    operation: Option<&str>,
) -> Result<()> {
    let store = crate::env::broker::load_store(config).await?;
    let existing = store
        .file_policies
        .iter()
        .find(|p| p.name == name)
        .context("file policy does not exist")?;
    let old: serde_json::Value = serde_json::from_str(&existing.descriptor)?;
    let remote = old
        .get("workspace")
        .and_then(|v| v.as_str())
        .context("file policy workspace missing")?;
    let candidate = capture(
        config,
        Some(workspace),
        mode,
        groups,
        app,
        operation,
        Some(remote),
    )
    .await?;
    let new = candidate.descriptor()?;
    println!(
        "{}",
        crate::output::colorize_unified_diff(&file_policy_diff(&old, &new)?)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_policy_changes_recheck_creation_replacement_and_revocation() {
        use FilePolicyAction::*;
        let root = crate::test_support::make_temp_dir("file-policy-review").await;
        let config = crate::config::Config::new_for_test(&root);
        let empty = PolicyStore::default();
        let create = FilePolicyChange::plan(&empty, Enroll, "dev", "new".into()).unwrap();
        let name = create.name().to_owned();
        assert!(FilePolicyChange::plan(&empty, Update(&name), "dev", "new".into()).is_err());
        // Simulate a collision with the automatic name without relying on a hash collision.
        let original = PolicyStore {
            version: 2,
            file_policies: vec![FilePolicy {
                name: name.clone(),
                ssh_target: "dev".into(),
                descriptor: "old".into(),
            }],
            ..Default::default()
        };
        broker::store::save_store(&config, &original).await.unwrap();
        assert!(create.apply(&config).await.is_err());
        assert!(FilePolicyChange::plan(&original, Enroll, "dev", "new".into()).is_err());
        let update =
            || FilePolicyChange::plan(&original, Update(&name), "dev", "new".into()).unwrap();
        for revoked in [false, true] {
            let reviewed = update();
            let mut current = original.clone();
            if revoked {
                current.file_policies.clear();
            } else {
                current.file_policies[0].descriptor = "edited".into();
            }
            broker::store::save_store(&config, &current).await.unwrap();
            assert!(reviewed.apply(&config).await.is_err());
            assert_eq!(broker::load_store(&config).await.unwrap(), current);
        }

        let reviewed = update();
        let mut current = original.clone();
        current.file_policies.push(FilePolicy {
            name: "another".into(),
            ssh_target: "prod".into(),
            descriptor: "new".into(),
        });
        broker::store::save_store(&config, &current).await.unwrap();
        reviewed.apply(&config).await.unwrap();
        current.file_policies[0].descriptor = "new".into();
        assert_eq!(broker::load_store(&config).await.unwrap(), current);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn binary_chunks_preserve_empty_and_large_files() {
        for bytes in [Vec::new(), vec![0xff; CHUNK * 9 + 1]] {
            let mut wire = Vec::new();
            send_blob(&mut wire, "nonce", 2, &bytes).await.unwrap();
            let received = receive_blob(&mut std::io::Cursor::new(wire), "nonce", 2, MAX_FILE)
                .await
                .unwrap();
            assert_eq!(*received, bytes);
        }
    }
    #[tokio::test]
    async fn rejects_wrong_association_and_limits() {
        let mut wire = Vec::new();
        send_blob(&mut wire, "nonce", 0, b"test").await.unwrap();
        for (nonce, index, limit) in [("other", 0, 10), ("nonce", 1, 10), ("nonce", 0, 3)] {
            assert!(
                receive_blob(&mut std::io::Cursor::new(&wire), nonce, index, limit)
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn file_policy_allows_only_explicit_subset_of_unchanged_bindings() {
        let policy = serde_json::json!({"workspace":"/srv/workspace.toml", "mappings":["one","two"], "ciphertexts":{"one":"hash1","two":"hash2"}, "release":["one","two"], "operation":"install", "permissions":{"mode":"0400"}});
        let mut request = policy.clone();
        request["release"] = serde_json::json!(["two"]);
        assert!(policy_matches(&policy.to_string(), &request.to_string()));
        for (key, value) in [
            ("operation", serde_json::json!("upgrade")),
            ("workspace", serde_json::json!("/other/workspace.toml")),
            (
                "ciphertexts",
                serde_json::json!({"one":"changed","two":"hash2"}),
            ),
            ("release", serde_json::json!(["new-file"])),
            ("permissions", serde_json::json!({"mode":"0644"})),
        ] {
            let mut changed = request.clone();
            changed[key] = value;
            assert!(!policy_matches(&policy.to_string(), &changed.to_string()));
        }
    }

    #[tokio::test]
    async fn file_chunks_reject_reordered_empty_and_changed_length_frames() {
        let chunk = |offset, length, data: &str| Chunk {
            nonce: "n".into(),
            index: 0,
            offset,
            length,
            data: Zeroizing::new(data.into()),
        };
        for (frames, expected) in [
            (vec![chunk(1, 2, "YQ==")], "association/order mismatch"),
            (vec![chunk(0, 2, "")], "empty intermediate"),
            (vec![chunk(0, 1, "YWJj")], "chunk length"),
            (
                vec![chunk(0, 2, "YQ=="), chunk(1, 3, "YQ==")],
                "length changed",
            ),
        ] {
            let mut wire = Vec::new();
            for frame in frames {
                protocol::write_message(&mut wire, &frame).await.unwrap();
            }
            let error = receive_blob(&mut wire.as_slice(), "n", 0, 10)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(expected), "{expected}: {error}");
        }
    }
}
