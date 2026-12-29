//! age-backed secret storage: base64-encoded ciphertext round-tripped through
//! the `age` CLI, supporting multi-recipient encryption so a secret sealed
//! once can be decrypted by any teammate's identity — including Secure
//! Enclave and phone-backed identities, which require an independent user
//! authorization on decrypt. Ciphertext is tagged `age:` by the router in `secret::mod` so it
//! is never confused with untagged GPG ciphertext.

use crate::persist::OutputPath;
use anyhow::{Context, Result, bail};
use bech32::{Fe32IterExt, Hrp, primitives::decode::CheckedHrpstring};
use semver::Version;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use tokio::process::Command;

use super::exec::{TempFile, encode_base64_single_line, write_stdin_and_wait};
use crate::{output::escape_controls, proc::ensure_command};

const MINIMUM_AGE_VERSION: &str = "1.3.0";

pub async fn encrypt_age_secret_to_base64(
    plaintext: &[u8],
    recipients: &[String],
) -> Result<String> {
    if plaintext.is_empty() {
        bail!("secret is empty");
    }
    let recipients = validate_recipients(recipients)?;

    preflight_age().await?;
    preflight_recipient_plugins(&recipients)?;

    let encrypted = encrypt_age(plaintext, &recipients).await?;
    Ok(encode_base64_single_line(&encrypted))
}

pub(super) async fn decrypt_base64_age_secret(
    state: &Path,
    encoded: &str,
    identities: &[PathBuf],
) -> Result<String> {
    decrypt_base64_age(
        TempFile::plan(state, "shine-age-secret")?,
        encoded,
        identities,
        false,
    )
    .await
}

pub(super) async fn decrypt_hybrid_key(
    output: OutputPath,
    encoded: &str,
    identities: &[PathBuf],
) -> Result<String> {
    decrypt_base64_age(output, encoded, identities, true).await
}

async fn decrypt_base64_age(
    output: OutputPath,
    encoded_secret: &str,
    identities: &[PathBuf],
    key: bool,
) -> Result<String> {
    if encoded_secret.trim().is_empty() {
        bail!("secret is empty");
    }
    let inspection = inspect_decryption_identities(identities).await?;

    let encrypted_file = TempFile::stage(output, encoded_secret).await?;
    decrypt_age_file(encrypted_file.path(), identities, key, &inspection)
        .await
        .map_err(|error| inspection.describe_failure(error))
}

pub(super) async fn encrypt_bytes(plaintext: &[u8], recipients: &[String]) -> Result<String> {
    preflight_recipients(recipients).await?;
    let mut command = Command::new("age");
    for recipient in recipients {
        command.arg("-r").arg(recipient.trim());
    }
    let child = command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let bytes = super::exec::write_stdin_and_read_bytes(child, plaintext, 24 * 1024 * 1024).await?;
    anyhow::ensure!(!bytes.is_empty(), "empty age ciphertext");
    Ok(encode_base64_single_line(&bytes))
}

pub(super) async fn decrypt_bytes(
    state: &Path,
    encoded: &str,
    identities: &[PathBuf],
    limit: usize,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let output = TempFile::plan(state, "shine-age-file")?;
    let identity_plugins = inspect_decryption_identities(identities).await?;
    let file = TempFile::stage(output, encoded).await?;
    let mut command = Command::new("age");
    command.arg("-d");
    for identity in identities {
        command.arg("-i").arg(identity);
    }
    let child = command
        .arg(file.path())
        .kill_on_drop(true)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::piped())
        .stderr(if phone_terminal_output_enabled(&identity_plugins) {
            std::process::Stdio::inherit()
        } else {
            std::process::Stdio::piped()
        })
        .spawn()?;
    super::exec::read_bytes_output(child, limit)
        .await
        .map_err(|error| identity_plugins.describe_failure(error))
}

pub(super) async fn is_decrypt_candidate(identities: &[PathBuf]) -> Result<bool> {
    let inspection = match inspect_decryption_identities(identities).await {
        Ok(inspection) => inspection,
        // A cycle must not silently select GPG.
        Err(error) if error.is::<crate::proc::RecursiveProxy>() => return Err(error),
        Err(_) => return Ok(false),
    };
    Ok(inspection.has_other_identity
        || inspection.plugins.is_empty()
        || inspection
            .plugins
            .iter()
            .any(|plugin| ensure_command(plugin).is_ok()))
}

async fn inspect_decryption_identities(identities: &[PathBuf]) -> Result<IdentityPluginInspection> {
    let inspection = inspect_identity_plugins(identities).await?;
    preflight_age().await?;
    Ok(inspection)
}

pub(super) async fn preflight_recipients(recipients: &[String]) -> Result<()> {
    let recipients = validate_recipients(recipients)?;
    preflight_age().await?;
    preflight_recipient_plugins(&recipients)
}

pub(super) async fn preflight_age() -> Result<()> {
    ensure_command("age")?;
    let output = crate::proc::tool_command("age")
        .arg("--version")
        .output()
        .await
        .context("checking age version")?;
    if !output.status.success() {
        crate::proc::check_proxy_failure(&output.stderr)?;
        bail!("age 1.3 or newer is required; `age --version` failed");
    }
    let stdout = String::from_utf8(output.stdout).context("age --version output is not UTF-8")?;
    validate_age_version(&stdout)?;
    Ok(())
}

fn validate_age_version(output: &str) -> Result<Version> {
    let version = parse_age_version(output)?;
    let minimum = Version::parse(MINIMUM_AGE_VERSION).expect("minimum age version is valid");
    if version < minimum {
        bail!("age 1.3 or newer is required; found {version}");
    }
    Ok(version)
}

fn parse_age_version(output: &str) -> Result<Version> {
    let raw = output
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .trim_start_matches('v');
    Version::parse(raw).context("could not parse age version; age 1.3 or newer is required")
}

fn preflight_recipient_plugins(recipients: &[&str]) -> Result<()> {
    if recipients
        .iter()
        .any(|recipient| recipient.starts_with("age1se1"))
        && ensure_command("age-plugin-se").is_err()
    {
        bail!(
            "legacy age1se recipient requires age-plugin-se for encryption; with age 1.3 or newer, run `shine state migrate --dry-run` and then `shine state migrate` to convert configured recipients to age1tag"
        );
    }
    if recipients
        .iter()
        .any(|recipient| recipient.starts_with("age1phone1"))
        && ensure_command("age-plugin-phone").is_err()
    {
        bail!(
            "age1phone recipient requires age-plugin-phone on every computer that seals for it; install age-plugin-phone and retry, or upgrade the desktop plugin and phone app to tagged-recipient support, export with `age-plugin-phone recipients -i <IDENTITY_STUB> --recipient-type tag`, verify and replace the configured recipient before resealing; `shine state migrate` does not convert phone recipients"
        );
    }
    Ok(())
}

pub(super) fn secure_enclave_recipient_to_tag(recipient: &str) -> Result<String> {
    let decoded = CheckedHrpstring::new::<crate::secret::AgeBech32>(recipient)
        .context("legacy Secure Enclave recipient is not valid Bech32")?;
    if decoded.hrp() != Hrp::parse("age1se")? {
        bail!("legacy Secure Enclave recipient must use the age1se Bech32 encoding");
    }
    // Re-tag the original 5-bit symbols without truncating or normalizing their padding.
    Ok(decoded
        .fe32_iter()
        .with_checksum::<crate::secret::AgeBech32>(&Hrp::parse("age1tag")?)
        .chars()
        .collect())
}

fn phone_terminal_output_requested(transport: Option<&OsStr>, messages: Option<&OsStr>) -> bool {
    let transport = transport.and_then(OsStr::to_str).map(str::trim);
    let qr_transport = match transport {
        Some(value) if value.eq_ignore_ascii_case("qr") => true,
        Some(value) if value.eq_ignore_ascii_case("auto") => !cfg!(windows),
        None => !cfg!(windows),
        _ => false,
    };
    qr_transport
        || messages.and_then(OsStr::to_str).is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
}

fn validate_recipients(recipients: &[String]) -> Result<Vec<&str>> {
    if recipients.is_empty() {
        bail!("recipients is empty");
    }
    let mut cleaned = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        let trimmed = recipient.trim();
        if trimmed.is_empty() {
            bail!("recipient is empty");
        }
        if trimmed.chars().any(char::is_whitespace) {
            bail!(
                "recipient must not contain whitespace: {}",
                escape_controls(trimmed)
            );
        }
        cleaned.push(trimmed);
    }
    Ok(cleaned)
}

fn phone_terminal_output_enabled(inspection: &IdentityPluginInspection) -> bool {
    inspection.phone_identity_count > 0
        && phone_terminal_output_requested(
            std::env::var_os("AGE_PLUGIN_PHONE_TRANSPORT").as_deref(),
            std::env::var_os("AGE_PLUGIN_PHONE_MESSAGES").as_deref(),
        )
}

#[derive(Debug, Default)]
struct IdentityPluginInspection {
    plugins: Vec<&'static str>,
    has_other_identity: bool,
    phone_identity_count: usize,
}

impl IdentityPluginInspection {
    // Report local availability after age fails without exposing captured backend stderr.
    fn describe_failure(&self, error: anyhow::Error) -> anyhow::Error {
        let missing: Vec<_> = self
            .plugins
            .iter()
            .copied()
            .filter(|plugin| ensure_command(plugin).is_err())
            .collect();
        if missing.is_empty() {
            error
        } else {
            error.context(format!(
                "configured age identity plugins missing from PATH: {}",
                missing.join(", ")
            ))
        }
    }
}

pub(crate) async fn check_identity_files(identities: &[PathBuf]) -> Result<()> {
    inspect_identity_plugins(identities).await.map(|_| ())
}

async fn inspect_identity_plugins(identities: &[PathBuf]) -> Result<IdentityPluginInspection> {
    if identities.is_empty() {
        bail!(
            "no age identity configured; run `shine env secret identity init` or set age_identity in config.toml"
        );
    }
    let mut inspection = IdentityPluginInspection::default();
    for identity in identities {
        if !identity.is_file() {
            bail!(
                "age identity file not found: {}",
                escape_controls(&identity.display().to_string())
            );
        }
        let contents = tokio::fs::read_to_string(identity).await.with_context(|| {
            format!(
                "reading age identity {}",
                escape_controls(&identity.display().to_string())
            )
        })?;
        for line in contents.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // The final Bech32 separator ends the plugin name, including names
            // with embedded digits or hyphens.
            let plugin = match line.rsplit_once('1').map(|(prefix, _)| prefix) {
                Some("AGE-PLUGIN-PHONE-") => {
                    inspection.phone_identity_count += 1;
                    "age-plugin-phone"
                }
                Some("AGE-PLUGIN-SE-") => "age-plugin-se",
                _ => {
                    inspection.has_other_identity = true;
                    continue;
                }
            };
            if !inspection.plugins.contains(&plugin) {
                inspection.plugins.push(plugin);
            }
        }
    }
    Ok(inspection)
}

async fn decrypt_age_file(
    path: &Path,
    identities: &[PathBuf],
    key: bool,
    identity_plugins: &IdentityPluginInspection,
) -> Result<String> {
    let terminal_output = phone_terminal_output_enabled(identity_plugins);
    let quiet_phone_progress = identity_plugins.phone_identity_count > 0 && !terminal_output;
    let mut command = crate::proc::tool_command("age");
    command.kill_on_drop(true).arg("-d");
    for identity in identities {
        command.arg("-i").arg(identity);
    }
    command.arg(path);

    let output = command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::piped())
        .stderr(if key || quiet_phone_progress {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::inherit()
        })
        .spawn()
        .with_context(|| "running age -d")?;

    if key {
        return contextualize_hybrid_key_error(
            super::exec::read_key_output(output, terminal_output).await,
            identity_plugins.phone_identity_count > 1,
        );
    }
    let output = output
        .wait_with_output()
        .await
        .context("waiting for age -d")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let diagnostic = stderr.trim();
        if !diagnostic.is_empty() {
            bail!("age decrypt failed: {diagnostic}");
        }
        bail!("age decrypt failed");
    }

    String::from_utf8(output.stdout).context("decrypted secret is not valid UTF-8")
}

fn contextualize_hybrid_key_error(
    result: Result<String>,
    multiple_phone_identities: bool,
) -> Result<String> {
    if multiple_phone_identities {
        return result.context(
            "multiple phone-backed age identities are configured; if an older age-plugin-phone stops at a nonmatching identity, upgrade the plugin or temporarily configure only the matching identity",
        );
    }
    result
}

async fn encrypt_age(plaintext: &[u8], recipients: &[&str]) -> Result<Vec<u8>> {
    let mut command = Command::new("age");
    command.arg("-e");
    for recipient in recipients {
        command.arg("-r").arg(recipient);
    }

    let output = command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .with_context(|| "running age -e")?;

    let output = write_stdin_and_wait(output, plaintext).await?;
    if !output.status.success() {
        bail!("age encrypt failed");
    }
    if output.stdout.is_empty() {
        bail!("age encrypt returned no ciphertext");
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_RECIPIENT: &str =
        "age1se1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwg5dz2dp";
    const TAGGED_RECIPIENT: &str =
        "age1tag1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwgc25f05";

    #[tokio::test]
    async fn empty_secret_fails_before_external_commands() {
        let err = decrypt_base64_age_secret(
            &std::env::temp_dir().join("test-state"),
            "",
            &[PathBuf::from("/does/not/matter")],
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("secret is empty"), "{err:#}");
    }

    #[test]
    fn parses_supported_age_versions() {
        assert_eq!(
            parse_age_version("v1.3.2\n").unwrap(),
            Version::new(1, 3, 2)
        );
        assert_eq!(
            parse_age_version("age v2.0.0\n").unwrap(),
            Version::new(2, 0, 0)
        );
        assert!(parse_age_version("age unknown\n").is_err());
        assert!(validate_age_version("v1.2.1\n").is_err());
        assert_eq!(
            validate_age_version("v1.3.0\n").unwrap(),
            Version::new(1, 3, 0)
        );
    }

    #[test]
    fn converts_secure_enclave_recipient_to_native_tag() {
        let converted = secure_enclave_recipient_to_tag(LEGACY_RECIPIENT).unwrap();
        assert_eq!(converted, TAGGED_RECIPIENT);
        assert_eq!(
            secure_enclave_recipient_to_tag(&LEGACY_RECIPIENT.to_uppercase()).unwrap(),
            TAGGED_RECIPIENT
        );
        let (_, legacy_data) = bech32::decode(LEGACY_RECIPIENT).unwrap();
        let (_, tagged_data) = bech32::decode(&converted).unwrap();
        assert_eq!(legacy_data, tagged_data);
    }

    #[test]
    fn secure_enclave_retagging_preserves_raw_symbols() {
        // Re-tagging historically preserves even non-byte-aligned 5-bit payloads.
        for (legacy, tagged) in [
            ("age1se1qsspa38", "age1tag1qslu3xe"),
            ("age1se1qpckpuwq", "age1tag1qphtdtsq"),
            ("age1se1qqqjflqpf", "age1tag1qqqsgmz73"),
        ] {
            assert_eq!(secure_enclave_recipient_to_tag(legacy).unwrap(), tagged);
        }
    }

    #[test]
    fn rejects_invalid_secure_enclave_recipient() {
        let mut bad_checksum = LEGACY_RECIPIENT.to_string();
        bad_checksum.pop();
        bad_checksum.push('q');

        assert!(secure_enclave_recipient_to_tag("age1se1invalid").is_err());
        assert!(secure_enclave_recipient_to_tag(&bad_checksum).is_err());
        assert!(secure_enclave_recipient_to_tag(TAGGED_RECIPIENT).is_err());
        let wrong_variant =
            bech32::encode::<bech32::Bech32m>(Hrp::parse("age1se").unwrap(), &[2; 33]).unwrap();
        assert!(secure_enclave_recipient_to_tag(&wrong_variant).is_err());
    }

    #[test]
    fn tagged_recipients_need_no_secure_enclave_plugin() {
        preflight_recipient_plugins(&["age1tag1example"]).unwrap();
    }

    #[test]
    fn missing_recipient_plugins_have_actionable_errors() {
        let _guard = crate::test_support::env_lock();
        // SAFETY: env_lock serializes process-environment mutation tests.
        unsafe {
            std::env::set_var(
                "PATH",
                std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
            )
        };

        let se = preflight_recipient_plugins(&["age1se1example"]).unwrap_err();
        let phone = preflight_recipient_plugins(&["age1phone1example"]).unwrap_err();

        assert!(se.to_string().contains("shine state migrate --dry-run"));
        assert!(phone.to_string().contains("every computer that seals"));
    }

    #[tokio::test]
    async fn empty_identities_fails_before_external_commands() {
        let err = decrypt_base64_age_secret(
            &std::env::temp_dir().join("test-state"),
            "c29tZS1jaXBoZXJ0ZXh0",
            &[],
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("no age identity configured"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn empty_plaintext_fails_before_external_commands() {
        let err = encrypt_age_secret_to_base64(b"", &["age1qexample".to_string()])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("secret is empty"), "{err:#}");
    }

    #[test]
    fn phone_terminal_output_is_explicit_or_required_by_qr() {
        for (transport, messages, expected) in [
            (None, None, !cfg!(windows)),
            (Some("auto"), None, !cfg!(windows)),
            (Some("adb"), Some("0"), false),
            (Some("qr"), None, true),
            (Some("wifi"), Some("true"), true),
        ] {
            assert_eq!(
                phone_terminal_output_requested(
                    transport.map(OsStr::new),
                    messages.map(OsStr::new)
                ),
                expected,
                "transport={transport:?}, messages={messages:?}"
            );
        }
    }

    #[tokio::test]
    async fn rejects_invalid_recipients_before_external_commands() {
        for (recipients, expected) in [
            (vec![], "recipients is empty"),
            (vec!["  ".to_string()], "recipient is empty"),
            (vec!["age1 abc".to_string()], "must not contain whitespace"),
        ] {
            let err = encrypt_age_secret_to_base64(b"secret", &recipients)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains(expected),
                "{recipients:?}: {err:#}"
            );
        }
    }

    #[tokio::test]
    async fn missing_identity_file_fails_before_decrypt() {
        let missing = PathBuf::from("/tmp/shine-age-identity-does-not-exist-in-test");
        let err = decrypt_base64_age_secret(
            &std::env::temp_dir().join("test-state"),
            "c29tZS1jaXBoZXJ0ZXh0",
            &[missing],
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("age identity file not found"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn unreadable_identity_diagnostic_encodes_path_and_retains_io_cause() {
        let dir = std::env::temp_dir().join(format!("shine-age-read-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&dir).await.unwrap();
        let path = dir.join(if cfg!(unix) {
            "invalid\nFORGED\r\t\u{1b}"
        } else {
            "invalid中文"
        });
        let content = b"PRIVATE_IDENTITY\xff";
        tokio::fs::write(&path, content).await.unwrap();
        let error = inspect_identity_plugins(std::slice::from_ref(&path))
            .await
            .unwrap_err();
        assert!(
            error
                .chain()
                .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
        );
        let text = format!("{error:#}");
        assert!(text.contains("reading age identity"));
        assert!(
            !text.contains(['\r', '\t', '\u{1b}']) && !text.contains("\nFORGED"),
            "{text:?}"
        );
        assert!(!text.contains("PRIVATE_IDENTITY"));
        assert_eq!(tokio::fs::read(&path).await.unwrap(), content);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn detects_each_supported_identity_plugin_once() {
        let dir = std::env::temp_dir().join(format!("shine-age-plugins-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let secure_enclave = dir.join("secure-enclave.txt");
        let phone = dir.join("phone.txt");
        tokio::fs::write(&secure_enclave, "AGE-PLUGIN-SE-1EXAMPLE\n")
            .await
            .unwrap();
        tokio::fs::write(
            &phone,
            "AGE-PLUGIN-PHONE-1EXAMPLE\nAGE-PLUGIN-PHONE-1DUPLICATE\n",
        )
        .await
        .unwrap();

        let inspection = inspect_identity_plugins(&[secure_enclave, phone])
            .await
            .unwrap();
        assert_eq!(
            inspection.plugins,
            vec!["age-plugin-se", "age-plugin-phone"]
        );
        assert_eq!(inspection.phone_identity_count, 2);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn hybrid_failure_explains_multiple_phone_identity_compatibility() {
        let err =
            contextualize_hybrid_key_error(Err(anyhow::anyhow!("hybrid unwrap failed")), true)
                .unwrap_err();
        let diagnostic = format!("{err:#}");
        assert!(diagnostic.contains("multiple phone-backed age identities"));
        assert!(diagnostic.contains("upgrade the plugin"));
        assert!(diagnostic.contains("hybrid unwrap failed"));
    }
}
