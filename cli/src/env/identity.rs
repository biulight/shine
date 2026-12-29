//! `shine env secret identity init/list`: generate and inspect age identities used
//! to decrypt `age:`-tagged secrets, including Secure Enclave (Touch ID)
//! identities minted by `age-plugin-se` or paired through `age-plugin-phone`.

use crate::commands::PhoneRecipientType;
use anyhow::{Context, Result, bail};
use bech32::{Hrp, primitives::decode::CheckedHrpstring};
use serde::Deserialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use zeroize::Zeroizing;

use crate::config::Config;
use crate::output::escape_controls;
use crate::proc::ensure_command;
use crate::{colors, path_display};

const DEFAULT_ACCESS_CONTROL: &str = "any-biometry";
const VALID_ACCESS_CONTROLS: &[&str] = &[
    "any-biometry",
    "any-biometry-or-passcode",
    "current-biometry",
    "passcode",
];
const PHONE_SETUP_RESULT_VERSION: u16 = 1;
const MAX_PHONE_SETUP_RESULT_BYTES: usize = 16 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PhoneSetupResult {
    schema_version: u16,
    identity_path: PathBuf,
    recipient: String,
}

pub async fn handle_phone_identity_init(
    config: &Config,
    recipient_type: PhoneRecipientType,
    label: Option<&str>,
    transport: &str,
    adb_serial: Option<&str>,
) -> Result<()> {
    ensure_phone_supported(std::env::consts::OS)?;
    anyhow::ensure!(
        !config.is_project_config(),
        "phone pairing requires user settings"
    );
    let settings = config.user_write_target()?;
    if recipient_type == PhoneRecipientType::Tag {
        crate::secret::preflight_age().await?;
    }
    ensure_command("age-plugin-phone")?;
    let system_label = if label.is_none() {
        read_phone_computer_name().await
    } else {
        None
    };
    let label = resolve_phone_label(label, system_label.as_deref())?;
    let result = run_phone_setup(
        "age-plugin-phone",
        recipient_type,
        &label,
        transport,
        adb_serial,
    )
    .await?;
    validate_phone_setup_result(&result, recipient_type).await?;

    let identity_value = result
        .identity_path
        .to_str()
        .context("phone identity path is not valid Unicode")?;
    // Even a freshly reloaded list can go stale while waiting for the save lock.
    // Pairing is complete, so the generic config retry advice is unsafe here.
    let recovery = |action: &str| {
        anyhow::anyhow!(
            "Phone pairing succeeded, but Shine could not {action} {}. \
             The pairing remains active; do not start another setup. \
             Check the current config and fix any errors. Keep existing identities. \
             If you use the implicit default identity, list its absolute path first. \
             Append this TOML string to the top-level age_identities array if missing:\n\n{}",
            escape_controls(&path_display::format(config.config_path())),
            toml::Value::String(identity_value.to_owned()),
        )
    };
    settings.verify().map_err(|_| recovery("save changes to"))?;
    let mut global = Config::load_global_runtime_for_dry_run()
        .await
        .map_err(|_| recovery("reload"))?;
    add_age_identity_path(
        &mut global,
        &result.identity_path,
        identity_value.to_owned(),
    );
    // Merge the fresh identity list only into the originally selected runtime.
    async {
        let guard = settings.lock().await?;
        global.save_locked(&guard).await
    }
    .await
    .map_err(|_| recovery("save changes to"))?;

    println!(
        "{}",
        colors::green(&format!(
            "configured phone-backed age identity at {}",
            escape_controls(&path_display::format(&result.identity_path))
        ))
    );
    println!("  recipient: {}", result.recipient);
    println!(
        "  global config: {}",
        escape_controls(&path_display::format(global.config_path()))
    );
    println!();
    println!(
        "{}",
        colors::dim(
            "Add this phone recipient together with an independently verified recovery recipient to age_recipients or the workspace [env.encryption] table. Never use the preview phone recipient as the only recipient for retained data."
        )
    );
    if global.secret_backend.as_deref() != Some("age") {
        println!(
            "{}",
            colors::dim(
                "The global secret_backend was not changed. Set secret_backend = \"age\" explicitly if age should become the default for encrypt/seal."
            )
        );
    }
    Ok(())
}

pub async fn handle_identity_init(
    config: &Config,
    touch_id: bool,
    access_control: Option<&str>,
    output: Option<&Path>,
    force: bool,
) -> Result<()> {
    ensure_touch_id_supported(touch_id, std::env::consts::OS)?;
    if !touch_id && access_control.is_some() {
        bail!("--access-control only applies with --touch-id");
    }
    let access_control = access_control.unwrap_or(DEFAULT_ACCESS_CONTROL);
    if touch_id {
        validate_access_control(access_control)?;
    }

    let output_path = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_identity_path(config));
    let target =
        crate::persist::external_output(config.shine_dir(), &output_path).with_context(|| {
            format!(
                "creating identity at {}",
                escape_controls(&output_path.display().to_string())
            )
        })?;
    if output_path.exists() && !force {
        bail!(
            "{} already exists; pass --force to overwrite",
            escape_controls(&output_path.display().to_string())
        );
    }
    if let Some(parent) = target.resolved.parent() {
        tokio::fs::create_dir_all(parent).await.with_context(|| {
            format!(
                "creating {}",
                escape_controls(&parent.display().to_string())
            )
        })?;
    }

    // Capture presentation data before keygen can change the working directory's
    // availability. Resolve the parent so `../identity.txt` remains usable too.
    let identity_hint =
        if config.age_identity.is_none() && output_path != default_identity_path(config) {
            let absolute_output = std::path::absolute(&output_path)
                .context("resolving identity path for the configuration hint")?;
            let parent = tokio::fs::canonicalize(
                absolute_output
                    .parent()
                    .context("identity path has no parent")?,
            )
            .await
            .context("resolving identity parent for the configuration hint")?;
            let target = parent.join(
                absolute_output
                    .file_name()
                    .context("identity path has no file name")?,
            );
            Some(target)
        } else {
            None
        };

    let program = if touch_id {
        "age-plugin-se"
    } else {
        "age-keygen"
    };
    ensure_command(program)?;
    let recipient = generate_identity(program, touch_id, access_control, target, force).await?;
    println!(
        "{}",
        colors::green(&format!(
            "generated age identity at {}",
            escape_controls(&path_display::format(&output_path))
        ))
    );
    println!("  recipient: {}", escape_controls(&recipient));
    println!();
    println!(
        "{}",
        colors::dim(
            "Add this recipient to age_recipients in config.toml (or [env.encryption] in \
             shine.workspace.toml) so others can decrypt secrets sealed for it."
        )
    );
    if config.secret_backend.as_deref() != Some("age") {
        println!(
            "{}",
            colors::dim(
                "Set secret_backend = \"age\" in config.toml to make age the default for \
                 `shine env secret encrypt`/`shine env secret seal`."
            )
        );
    }
    if let Some(path) = identity_hint {
        let hint = match path.to_str() {
            Some(value) => format!(
                "Set age_identity = {} in config.toml so shine can find this identity.",
                toml::Value::String(value.to_owned())
            ),
            None => {
                "Identity path is non-UTF-8; copyable age_identity assignment omitted.".to_string()
            }
        };
        println!("{}", colors::dim(&hint));
    }
    Ok(())
}

fn touch_id_keygen_args(access_control: &str, output_path: &Path) -> Vec<OsString> {
    vec![
        "keygen".into(),
        "--recipient-type=tag".into(),
        format!("--access-control={access_control}").into(),
        "-o".into(),
        output_path.as_os_str().to_owned(),
    ]
}

pub async fn handle_identity_list(config: &Config) -> Result<()> {
    let identities = config.decryption_identities()?;
    if identities.is_empty() {
        println!(
            "{}",
            colors::dim("No age identity configured. Run `shine env secret identity init`.")
        );
        return Ok(());
    }
    for identity in &identities {
        let source = escape_controls(&path_display::format(identity));
        let contents = Zeroizing::new(
            tokio::fs::read_to_string(identity)
                .await
                .with_context(|| format!("reading {source}"))?,
        );
        for recipient in list_recipients(&contents)
            .await
            .with_context(|| format!("listing recipients in {source}"))?
        {
            println!("{source}  {}", escape_controls(&recipient));
        }
    }
    Ok(())
}

async fn list_recipients(contents: &str) -> Result<Vec<String>> {
    let mut native_keys = Zeroizing::new(String::new());
    let mut recipients = Vec::new();
    let mut metadata = None;
    for line in contents.lines().map(str::trim) {
        if let Some(comment) = line.strip_prefix('#') {
            let comment = comment.trim();
            if let Some(value) = comment
                .strip_prefix("recipient:")
                .or_else(|| comment.strip_prefix("public key:"))
            {
                metadata = value
                    .split_whitespace()
                    .next()
                    .filter(|value| value.starts_with("age1"));
            }
        } else if line.starts_with("AGE-SECRET-KEY-") {
            native_keys.push_str(line);
            native_keys.push('\n');
            recipients.push(String::new());
            metadata = None;
        } else if !line.is_empty() {
            anyhow::ensure!(line.starts_with("AGE-PLUGIN-"), "unsupported age identity");
            recipients.push(
                metadata
                    .take()
                    .context("no public recipient metadata for plugin identity")?
                    .to_owned(),
            );
        }
    }
    anyhow::ensure!(!recipients.is_empty(), "no identities found");
    if native_keys.is_empty() {
        return Ok(recipients);
    }

    // Only native identity lines reach keygen, even in a file containing hardware stubs.
    let child = Command::new("age-keygen")
        .arg("-y")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("starting age-keygen -y for native identities")?;
    let output = crate::secret::write_stdin_and_wait(child, native_keys.as_bytes()).await?;
    anyhow::ensure!(
        output.status.success(),
        "age-keygen -y failed to derive native recipients"
    );
    let mut derived = std::str::from_utf8(&output.stdout)
        .context("invalid age-keygen output encoding")?
        .lines();
    for recipient in recipients.iter_mut().filter(|value| value.is_empty()) {
        *recipient = derived
            .next()
            .filter(|line| line.starts_with("age1"))
            .context("expected a public recipient from age-keygen")?
            .to_owned();
    }
    anyhow::ensure!(
        derived.next().is_none(),
        "unexpected extra recipient from age-keygen"
    );
    Ok(recipients)
}

fn ensure_phone_supported(os: &str) -> Result<()> {
    if !matches!(os, "windows" | "macos") {
        bail!(
            "phone-backed identity setup requires Windows or macOS (experimental); use age-plugin-phone directly for diagnostic interoperability on other platforms"
        );
    }
    Ok(())
}

async fn read_phone_computer_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .stdin(Stdio::null())
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8(output.stdout).ok()?.trim_end().to_owned())
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").ok()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

fn resolve_phone_label(explicit: Option<&str>, system_label: Option<&str>) -> Result<String> {
    let label = explicit.map(str::to_owned).unwrap_or_else(|| {
        system_label
            .filter(|value| !value.trim().is_empty() && value.len() <= 64)
            .map(str::to_owned)
            .unwrap_or_else(|| "Shine desktop".to_string())
    });
    if label.trim().is_empty() {
        bail!("--label must not be empty");
    }
    if label.len() > 64 {
        bail!("--label must be at most 64 UTF-8 bytes");
    }
    Ok(label)
}

async fn run_phone_setup(
    program: &str,
    recipient_type: PhoneRecipientType,
    label: &str,
    transport: &str,
    adb_serial: Option<&str>,
) -> Result<PhoneSetupResult> {
    let mut command = Command::new(program);
    command
        .arg("setup")
        .arg("--label")
        .arg(label)
        .arg("--transport")
        .arg(transport)
        .arg("--json")
        .arg("--recipient-type")
        .arg(recipient_type.as_str())
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if let Some(serial) = adb_serial {
        command.arg("--adb-serial").arg(serial);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("running {program} setup"))?;
    let stdout = child
        .stdout
        .take()
        .context("capturing age-plugin-phone setup result")?;
    let (status, bytes) = tokio::join!(child.wait(), read_bounded_output(stdout));
    let status = status.context("waiting for age-plugin-phone setup")?;
    let bytes = bytes?;
    if !status.success() {
        bail!(
            "age-plugin-phone setup failed; use a plugin version supporting --recipient-type and a matching phone app. No fallback or second setup was attempted"
        );
    }
    serde_json::from_slice(&bytes).context("invalid age-plugin-phone setup result")
}

async fn read_bounded_output(mut stdout: tokio::process::ChildStdout) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut overflow = false;
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stdout
            .read(&mut chunk)
            .await
            .context("reading age-plugin-phone setup result")?;
        if read == 0 {
            break;
        }
        if output.len().saturating_add(read) <= MAX_PHONE_SETUP_RESULT_BYTES {
            output.extend_from_slice(&chunk[..read]);
        } else {
            overflow = true;
        }
    }
    if overflow {
        bail!("age-plugin-phone setup result exceeded the size limit");
    }
    Ok(output)
}

async fn validate_phone_setup_result(
    result: &PhoneSetupResult,
    recipient_type: PhoneRecipientType,
) -> Result<()> {
    if result.schema_version != PHONE_SETUP_RESULT_VERSION {
        bail!(
            "unsupported age-plugin-phone setup result version {}",
            result.schema_version
        );
    }
    validate_phone_recipient(&result.recipient, recipient_type)?;
    if !result.identity_path.is_absolute() {
        bail!("age-plugin-phone returned a non-absolute identity path");
    }
    let metadata = tokio::fs::symlink_metadata(&result.identity_path)
        .await
        .with_context(|| {
            format!(
                "reading {}",
                escape_controls(&result.identity_path.display().to_string())
            )
        })?;
    if !metadata.file_type().is_file() {
        bail!("age-plugin-phone identity stub is not a regular file");
    }
    let contents = tokio::fs::read_to_string(&result.identity_path)
        .await
        .with_context(|| {
            format!(
                "reading {}",
                escape_controls(&result.identity_path.display().to_string())
            )
        })?;
    if !contents
        .lines()
        .map(str::trim)
        .any(|line| line.starts_with("AGE-PLUGIN-PHONE-"))
    {
        bail!("age-plugin-phone identity stub has no phone plugin identity");
    }
    let recipient = extract_recipient(&result.identity_path).await?;
    if recipient != result.recipient {
        bail!("age-plugin-phone setup result does not match its identity stub");
    }
    Ok(())
}

fn validate_phone_recipient(recipient: &str, recipient_type: PhoneRecipientType) -> Result<()> {
    let decoded = CheckedHrpstring::new::<crate::secret::AgeBech32>(recipient)
        .context("age-plugin-phone returned an invalid Bech32 recipient")?;
    let expected = match recipient_type {
        PhoneRecipientType::Tag => "age1tag",
        PhoneRecipientType::Phone => "age1phone",
    };
    if decoded.hrp() != Hrp::parse(expected)? {
        bail!("age-plugin-phone returned a recipient that does not match the requested type");
    }
    // byte_iter drops trailing bits, so validate padding before converting.
    decoded
        .validate_segwit_padding()
        .context("invalid phone recipient payload")?;
    let bytes: Vec<u8> = decoded.byte_iter().collect();
    if bech32::encode::<crate::secret::AgeBech32>(decoded.hrp(), &bytes)? != recipient {
        bail!("age-plugin-phone returned a non-canonical recipient");
    }
    if bytes.is_empty()
        || (recipient_type == PhoneRecipientType::Tag
            && (bytes.len() != 33 || !matches!(bytes[0], 2 | 3)))
    {
        bail!("age-plugin-phone returned an invalid recipient public-key payload");
    }
    Ok(())
}

fn add_age_identity_path(config: &mut Config, path: &Path, value: String) {
    let current = config.resolved_age_identities();
    // Appending the first explicit path would otherwise disable the implicit default.
    if !config.has_explicit_age_identities()
        && let Some(default) = current.first().and_then(|path| path.to_str())
    {
        config.age_identities.push(default.to_owned());
    }
    if !current.iter().any(|item| item == path) {
        config.age_identities.push(value);
    }
}

fn ensure_touch_id_supported(touch_id: bool, os: &str) -> Result<()> {
    if touch_id && os != "macos" {
        bail!(
            "Secure Enclave identities require macOS; run `shine env secret identity init` without \
             --touch-id to generate a plain age identity"
        );
    }
    Ok(())
}

fn validate_access_control(value: &str) -> Result<()> {
    if !VALID_ACCESS_CONTROLS.contains(&value) {
        bail!(
            "unknown --access-control \"{}\"; expected one of: {}",
            escape_controls(value),
            VALID_ACCESS_CONTROLS.join(", ")
        );
    }
    Ok(())
}

fn default_identity_path(config: &Config) -> PathBuf {
    config.shine_dir().join("age").join("identity.txt")
}

/// A private directory gives keygen an absent output path without exposing its
/// bytes while it writes. Drop also cleans up spawn, validation and replace errors.
struct IdentityStage {
    path: PathBuf,
    dir: Option<cap_std::fs::Dir>,
    target: crate::persist::OutputPath,
}

impl IdentityStage {
    fn new(target: crate::persist::OutputPath) -> Result<Self> {
        let parent = target
            .resolved
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let path = parent.join(format!(".shine-identity-{}", uuid::Uuid::new_v4()));
        // Cleanup must remain bound to this physical parent even if the
        // caller's original alias changes during keygen.
        let target = target.related(&path)?;
        let builder = &mut std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .context("creating private identity staging directory")?;
        let dir = cap_std::fs::Dir::open_ambient_dir(&path, cap_std::ambient_authority())?;
        Ok(Self {
            path,
            dir: Some(dir),
            target,
        })
    }

    fn verify(&self) -> Result<()> {
        use cap_fs_ext::MetadataExt;
        self.target.verify()?;
        let held = self
            .dir
            .as_ref()
            .context("identity staging directory closed")?
            .dir_metadata()?;
        let current = cap_std::fs::Dir::open_ambient_dir(&self.path, cap_std::ambient_authority())?
            .dir_metadata()?;
        anyhow::ensure!(
            (held.dev(), held.ino()) == (current.dev(), current.ino()),
            "identity staging directory changed"
        );
        Ok(())
    }
}

impl Drop for IdentityStage {
    fn drop(&mut self) {
        if self.verify().is_ok()
            && let Some(dir) = self.dir.take()
        {
            let _ = dir.remove_file("identity.txt");
            // Windows cannot remove this directory by name with our handle still open.
            let _ = dir.remove_open_dir();
        }
    }
}

async fn generate_identity(
    program: &str,
    touch_id: bool,
    access_control: &str,
    target: crate::persist::OutputPath,
    force: bool,
) -> Result<String> {
    let stage = IdentityStage::new(target.clone())?;
    let generated = stage.path.join("identity.txt");
    let args = if touch_id {
        touch_id_keygen_args(access_control, &generated)
    } else {
        vec!["-o".into(), generated.as_os_str().to_owned()]
    };
    stage.verify()?;
    run_keygen(program, &args).await?;
    target.verify()?;
    stage.verify()?;
    let metadata = std::fs::symlink_metadata(&generated)?;
    anyhow::ensure!(metadata.is_file(), "keygen output must be a regular file");
    #[cfg(unix)]
    anyhow::ensure!(
        std::os::unix::fs::MetadataExt::nlink(&metadata) == 1,
        "keygen output has multiple links"
    );
    #[cfg(windows)]
    anyhow::ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 == 0,
        "keygen output cannot be a reparse point"
    );
    #[cfg(unix)]
    set_owner_only_permissions(&generated).await?;
    let recipient = extract_recipient(&generated).await?;
    stage.verify()?;
    tokio::fs::OpenOptions::new()
        .write(true)
        .open(&generated)
        .await?
        .sync_all()
        .await?;
    stage.verify()?;
    target.verify()?;
    crate::persist::replace_synced(&generated, &target.resolved, force).await?;
    Ok(recipient)
}

async fn run_keygen(program: &str, args: &[OsString]) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .kill_on_drop(true)
        .status()
        .await
        .with_context(|| format!("running {program}"))?;
    if !status.success() {
        bail!("{program} failed");
    }
    Ok(())
}

#[cfg(unix)]
async fn set_owner_only_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let permissions = std::fs::Permissions::from_mode(0o600);
    tokio::fs::set_permissions(path, permissions)
        .await
        .with_context(|| {
            format!(
                "setting permissions on {}",
                escape_controls(&path.display().to_string())
            )
        })
}

/// Extract an `age1...` recipient from an identity file's leading comment, as
/// written by native keygen and supported hardware plugins.
async fn extract_recipient(path: &Path) -> Result<String> {
    let contents = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("reading {}", escape_controls(&path.display().to_string())))?;
    contents
        .lines()
        .filter_map(|line| line.strip_prefix('#'))
        .map(str::trim)
        .find_map(|line| {
            line.split_whitespace()
                .find(|token| token.starts_with("age1"))
        })
        .map(str::to_string)
        .with_context(|| {
            format!(
                "no recipient found in {}",
                escape_controls(&path.display().to_string())
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::make_temp_dir;

    #[tokio::test]
    async fn identity_stage_cleans_partial_file_and_preserves_unrelated_entries() {
        let root = make_temp_dir("shine-identity-stage").await;
        for unrelated in [false, true] {
            let output = crate::persist::OutputPath::new(&root, &root.join("id")).unwrap();
            let stage = IdentityStage::new(output).unwrap();
            let path = stage.path.clone();
            std::fs::write(path.join("identity.txt"), "partial").unwrap();
            if unrelated {
                std::fs::write(path.join("unrelated"), "keep").unwrap();
            }
            drop(stage);
            assert!(!path.join("identity.txt").exists());
            assert_eq!(path.exists(), unrelated);
            if unrelated {
                assert_eq!(std::fs::read(path.join("unrelated")).unwrap(), b"keep");
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn touch_id_requires_macos() {
        let err = ensure_touch_id_supported(true, "linux").unwrap_err();
        assert!(err.to_string().contains("require macOS"), "{err:#}");
    }

    #[test]
    fn touch_id_allowed_on_macos() {
        assert!(ensure_touch_id_supported(true, "macos").is_ok());
    }

    #[test]
    fn non_touch_id_allowed_on_any_os() {
        assert!(ensure_touch_id_supported(false, "linux").is_ok());
        assert!(ensure_touch_id_supported(false, "windows").is_ok());
    }

    const TAG: &str = "age1tag1qgg72x2qfk9wg3wh0qg9u0v7l5dkq4jx69fv80p6wdus3ftg6flwgc25f05";
    const PHONE: &str = "age1phone1qypkk9737tsjcsj8lz7wdetr53q0yacr0kqjm6en5r62zw29mzvv99sa27n9c";

    #[test]
    fn phone_recipient_validation_checks_type_encoding_and_tag_structure() {
        validate_phone_recipient(TAG, PhoneRecipientType::Tag).unwrap();
        validate_phone_recipient(PHONE, PhoneRecipientType::Phone).unwrap();
        for (recipient, kind) in [
            (PHONE, PhoneRecipientType::Tag),
            (TAG, PhoneRecipientType::Phone),
            ("age1tag1invalid", PhoneRecipientType::Tag),
            ("age1phone1invalid", PhoneRecipientType::Phone),
            (&TAG.to_uppercase(), PhoneRecipientType::Tag),
        ] {
            assert!(validate_phone_recipient(recipient, kind).is_err());
        }
        for bytes in [vec![], vec![2; 32], vec![2; 34], vec![4; 33]] {
            let invalid =
                bech32::encode::<crate::secret::AgeBech32>(Hrp::parse("age1tag").unwrap(), &bytes)
                    .unwrap();
            assert!(validate_phone_recipient(&invalid, PhoneRecipientType::Tag).is_err());
        }
        let wrong_variant =
            bech32::encode::<bech32::Bech32m>(Hrp::parse("age1tag").unwrap(), &[2; 33]).unwrap();
        assert!(validate_phone_recipient(&wrong_variant, PhoneRecipientType::Tag).is_err());
    }

    #[test]
    fn phone_recipient_rejects_checksum_valid_invalid_padding() {
        // Valid Bech32 checksums, but excessive or nonzero byte-conversion padding.
        for recipient in [
            "age1phone1qr8zpud",
            "age1phone1qp58qllv",
            "age1phone1qqqjk6muw",
        ] {
            assert!(validate_phone_recipient(recipient, PhoneRecipientType::Phone).is_err());
        }
        validate_phone_recipient("age1phone1qqf352z7", PhoneRecipientType::Phone).unwrap();
    }

    #[test]
    fn phone_recipient_preserves_long_plugin_payloads() {
        use bech32::Checksum;
        crate::secret::AgeBech32::sanity_check();
        let recipient = bech32::encode::<crate::secret::AgeBech32>(
            Hrp::parse("age1phone").unwrap(),
            &[42; 700],
        )
        .unwrap();
        assert!(recipient.len() > 1023);
        validate_phone_recipient(&recipient, PhoneRecipientType::Phone).unwrap();
    }

    #[tokio::test]
    async fn tagged_phone_setup_keeps_the_phone_identity_stub() {
        let dir = make_temp_dir("shine-phone-test").await;
        let path = dir.join("phone.txt");
        let content = format!("# recipient: {TAG}\nAGE-PLUGIN-PHONE-1EXAMPLE\n");
        tokio::fs::write(&path, &content).await.unwrap();
        let result = PhoneSetupResult {
            schema_version: 1,
            identity_path: path.clone(),
            recipient: TAG.into(),
        };
        validate_phone_setup_result(&result, PhoneRecipientType::Tag)
            .await
            .unwrap();
        assert!(
            validate_phone_setup_result(&result, PhoneRecipientType::Phone)
                .await
                .is_err()
        );
        assert_eq!(extract_recipient(&path).await.unwrap(), TAG);
        assert_eq!(tokio::fs::read_to_string(path).await.unwrap(), content);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn phone_setup_allows_windows_and_macos_only() {
        assert!(ensure_phone_supported("windows").is_ok());
        assert!(ensure_phone_supported("macos").is_ok());
        for os in ["linux", "unknown"] {
            let err = ensure_phone_supported(os).unwrap_err();
            assert!(err.to_string().contains("Windows or macOS"), "{err:#}");
        }
    }

    #[test]
    fn explicit_phone_label_uses_the_plugin_byte_limit() {
        assert_eq!(
            resolve_phone_label(Some("Work laptop"), Some("System name")).unwrap(),
            "Work laptop"
        );
        assert!(resolve_phone_label(Some(" "), Some("System name")).is_err());
        assert!(resolve_phone_label(Some(&"桌".repeat(22)), None).is_err());
        assert!(resolve_phone_label(Some(&"a".repeat(64)), None).is_ok());
    }

    #[test]
    fn phone_label_uses_a_valid_system_name_or_fallback() {
        for name in ["Work Mac", "工作电脑", &"a".repeat(64)] {
            assert_eq!(resolve_phone_label(None, Some(name)).unwrap(), name);
        }
        for name in [
            None,
            Some(""),
            Some("  "),
            Some(&"桌".repeat(22)),
            Some(&format!(" {} ", "a".repeat(64))),
        ] {
            assert_eq!(resolve_phone_label(None, name).unwrap(), "Shine desktop");
        }
    }

    #[tokio::test]
    async fn identity_read_diagnostics_encode_paths_without_leaking_or_mutating_contents() {
        let root = make_temp_dir("shine-identity-errors").await;
        let missing = root.join("missing\nFORGED\r\t\u{1b}");
        let result = PhoneSetupResult {
            schema_version: PHONE_SETUP_RESULT_VERSION,
            identity_path: missing.clone(),
            recipient: PHONE.to_string(),
        };
        for error in [
            extract_recipient(&missing).await.unwrap_err(),
            validate_phone_setup_result(&result, PhoneRecipientType::Phone)
                .await
                .unwrap_err(),
        ] {
            assert!(
                error
                    .chain()
                    .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
            );
            let message = format!("{error:#}");
            assert!(!message.contains(['\r', '\t', '\u{1b}']), "{message:?}");
            assert!(
                message.contains(r"missing\nFORGED\r\t\u{1b}"),
                "{message:?}"
            );
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        let path = root.join(if cfg!(unix) {
            "invalid\nFORGED\r\t\u{1b}"
        } else {
            "invalid中文"
        });
        let contents = "PRIVATE_IDENTITY_CONTENT\n";
        tokio::fs::write(&path, contents).await.unwrap();
        let error = extract_recipient(&path).await.unwrap_err().to_string();
        assert!(error.contains("no recipient found"));
        assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
        assert!(!error.contains("\nFORGED") && !error.contains("PRIVATE_IDENTITY_CONTENT"));
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), contents);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn access_control_validates_known_values() {
        for value in VALID_ACCESS_CONTROLS {
            assert!(validate_access_control(value).is_ok());
        }
        for value in ["bogus", "bad\nFORGED\r\t\u{1b}"] {
            let err = validate_access_control(value).unwrap_err().to_string();
            assert!(err.contains("unknown --access-control"), "{err}");
            assert!(!err.contains(['\r', '\t', '\u{1b}']), "{err:?}");
            assert!(!err.contains("\nFORGED"), "{err:?}");
        }
    }

    #[test]
    fn touch_id_keygen_requests_native_tagged_recipient() {
        let args = touch_id_keygen_args("any-biometry", Path::new("identity.txt"));
        assert_eq!(
            args,
            [
                "keygen",
                "--recipient-type=tag",
                "--access-control=any-biometry",
                "-o",
                "identity.txt",
            ]
        );
    }

    #[test]
    fn touch_id_keygen_preserves_native_output_path() {
        #[cfg(unix)]
        let output = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(b"keys/identity-\xff".to_vec()))
        };
        #[cfg(windows)]
        let output = {
            use std::os::windows::ffi::OsStringExt;
            PathBuf::from(OsString::from_wide(&[b'k' as u16, 0xd800]))
        };
        let args = touch_id_keygen_args("any-biometry", &output);
        assert_eq!(args.len(), 5);
        assert_eq!(args[4], output.as_os_str());
    }

    #[tokio::test]
    async fn extracting_recipient_requires_a_public_key_comment() {
        let dir = make_temp_dir("shine-identity").await;
        let path = dir.join("identity.txt");
        tokio::fs::write(
            &path,
            "# created: 2026-01-01\n# public key: age1qexampleexampleexample\nAGE-SECRET-KEY-1EXAMPLE\n",
        )
        .await
        .unwrap();

        let recipient = extract_recipient(&path).await.unwrap();
        assert_eq!(recipient, "age1qexampleexampleexample");

        tokio::fs::write(&path, "AGE-SECRET-KEY-1EXAMPLE\n")
            .await
            .unwrap();

        let err = extract_recipient(&path).await.unwrap_err();
        assert!(err.to_string().contains("no recipient found"), "{err:#}");

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn phone_setup_result_must_match_the_identity_stub() {
        let dir = make_temp_dir("shine-phone-identity").await;
        let result = PhoneSetupResult {
            schema_version: PHONE_SETUP_RESULT_VERSION,
            identity_path: dir.join("identity.txt"),
            recipient: PHONE.into(),
        };
        let stub = format!(
            "# public age-plugin-phone identity stub\n# recipient: {PHONE}\nAGE-PLUGIN-PHONE-1EXAMPLE\n"
        );
        tokio::fs::write(&result.identity_path, stub).await.unwrap();
        validate_phone_setup_result(&result, PhoneRecipientType::Phone)
            .await
            .unwrap();

        tokio::fs::write(
            &result.identity_path,
            "# recipient: age1phone1actual\nAGE-PLUGIN-PHONE-1EXAMPLE\n",
        )
        .await
        .unwrap();
        let err = validate_phone_setup_result(&result, PhoneRecipientType::Phone)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("does not match"), "{err:#}");
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn phone_setup_uses_the_versioned_plugin_handoff() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = make_temp_dir("shine-phone-command").await;
        let program = dir.join("fake-age-plugin-phone");
        for (kind, recipient) in [
            (PhoneRecipientType::Tag, TAG),
            (PhoneRecipientType::Phone, PHONE),
        ] {
            let result_json = serde_json::json!({"schema_version": 1, "identity_path": "/tmp/phone-identity.txt", "recipient": recipient});
            let script = format!(
                r#"#!/bin/sh
[ "$1" = setup ] && [ "$2" = --label ] && [ "$3" = 'Work laptop' ] || exit 11
[ "$4" = --transport ] && [ "$5" = qr ] && [ "$6" = --json ] || exit 12
[ "$7" = --recipient-type ] && [ "$8" = {} ] || exit 13
[ "$9" = --adb-serial ] && [ "${{10}}" = 'device serial' ] && [ "$#" = 10 ] || exit 14
printf '%s\n' '{}'
"#,
                kind.as_str(),
                result_json
            );
            tokio::fs::write(&program, script).await.unwrap();
            tokio::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
                .await
                .unwrap();
            let result = run_phone_setup(
                program.to_str().unwrap(),
                kind,
                "Work laptop",
                "qr",
                Some("device serial"),
            )
            .await
            .unwrap();
            assert_eq!(result.schema_version, PHONE_SETUP_RESULT_VERSION);
            assert_eq!(
                result.identity_path,
                PathBuf::from("/tmp/phone-identity.txt")
            );
            assert_eq!(result.recipient, recipient);
        }
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unsupported_phone_setup_never_retries() {
        use std::os::unix::fs::PermissionsExt;
        let dir = make_temp_dir("shine-phone-test").await;
        let program = dir.join("old-plugin");
        let calls = dir.join("calls");
        tokio::fs::write(
            &program,
            format!("#!/bin/sh\nprintf x >> '{}'\nexit 2\n", calls.display()),
        )
        .await
        .unwrap();
        tokio::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
            .await
            .unwrap();
        let err = run_phone_setup(
            program.to_str().unwrap(),
            PhoneRecipientType::Tag,
            "test",
            "auto",
            None,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("--recipient-type"));
        assert_eq!(tokio::fs::read_to_string(calls).await.unwrap(), "x");
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn adding_phone_identity_preserves_implicit_default_identity() {
        let dir =
            std::env::temp_dir().join(format!("shine-phone-identity-{}", uuid::Uuid::new_v4()));
        let default_path = dir.join("age").join("identity.txt");
        let phone_path = dir.join("phone.txt");
        tokio::fs::create_dir_all(default_path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&default_path, "AGE-SECRET-KEY-1EXAMPLE\n")
            .await
            .unwrap();

        let register = |config: &mut Config| {
            add_age_identity_path(config, &phone_path, phone_path.to_str().unwrap().to_owned());
        };
        let default = std::slice::from_ref(&default_path);
        for (primary, extra, prior) in [
            (None, vec![], default),
            (Some("  "), vec![], default),
            (None, vec!["", "  "], default),
            (Some(" "), vec!["\t", ""], default),
            (
                Some("missing"),
                vec!["  ", "second"],
                &[dir.join("missing"), dir.join("second")],
            ),
            (
                Some(" "),
                vec!["first", "second", "first"],
                &[dir.join("first"), dir.join("second")],
            ),
        ] {
            let mut config = Config::new_for_test(&dir);
            config.age_identity = primary.map(str::to_owned);
            config.age_identities = extra.into_iter().map(str::to_owned).collect();
            let mut expected = prior.to_vec();
            expected.push(phone_path.clone());
            register(&mut config);
            assert_eq!(config.resolved_age_identities(), expected);
            let saved = config.age_identities.clone();
            register(&mut config);
            assert_eq!(config.age_identities, saved);
        }
        tokio::fs::remove_file(default_path).await.unwrap();
        let mut config = Config::new_for_test(&dir);
        register(&mut config);
        assert_eq!(config.resolved_age_identities(), [phone_path]);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn default_identity_path_is_under_shine_dir() {
        let dir = std::env::temp_dir().join(format!("shine-identity-{}", uuid::Uuid::new_v4()));
        let config = Config::new_for_test(&dir);

        assert_eq!(
            default_identity_path(&config),
            dir.join("age").join("identity.txt")
        );
    }
}
