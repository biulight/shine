//! `shine ssh`: wraps the system `ssh` binary to establish an interactive
//! session that also carries a session-scoped file-transfer channel back to
//! the local machine (see docs/ssh-local-transfer-prd.md).
//!
//! Architecture, confirmed against a real host via `scripts/spike-ssh-forward.sh`:
//! - We prepend our own `-R <remote-sock>:<local-forward-target>` to the
//!   user's ssh args (safe: ssh options may appear in any order before the
//!   destination).
//! - We replace the remote command with a wrapper that sets
//!   `SHINE_SSH_SESSION`/`SHINE_SSH_TOKEN`/`SHINE_SSH_REMOTE_SOCK` via `env`
//!   (not `SetEnv`/`SendEnv`, which most sshd configs don't accept), then
//!   `exec`s either the user's original remote command or their login shell.
//!   Explicit `--with`/`--with-secret` values join that process environment.
//! - sshd does NOT clean up the forwarded remote socket file on disconnect
//!   (confirmed by the spike), so the wrapper registers its own `trap ...
//!   EXIT` to remove it.
//!
//! The default remote mode is POSIX: it uses a Unix socket and a POSIX shell
//! wrapper regardless of the *local* platform. `--remote-shell windows` is
//! an explicit environment-forwarding-only mode: it sends a Base64-encoded
//! PowerShell bootstrap, preferring PowerShell 7 (`pwsh.exe`) and falling
//! back to Windows PowerShell (`powershell.exe`), and deliberately creates no
//! transfer listener or `-R` forward. Locally, the POSIX path's
//! `bind_local_listener` uses a Unix socket on macOS/Linux, or loopback TCP on
//! Windows.

mod arguments;
mod command;
use arguments::{
    ParsedSshArgs, VALUE_OPTION_LETTERS, build_ssh_invocation_args,
    build_windows_ssh_invocation_args, split_ssh_args,
};
use command::*;
mod agent;
mod broker;
// Drives the real agent over an in-process Unix socket pair, so it is
// unix-only (Windows is the local side only and has no `UnixListener`).
pub(crate) mod file_broker;
#[cfg(all(test, unix))]
mod integration_tests;
mod protocol;
mod session_context;
// `remote_client` dials the forwarded socket via a Unix stream: it only
// ever runs on the *remote* end of a session, which is always assumed
// Linux/macOS (see module docs), so it is unconditionally unix-only —
// unlike `agent`, which must compile on Windows too since Windows is
// supported as the *local* side.
#[cfg(unix)]
mod remote_client;

use crate::env::RESERVED_REMOTE_ENV;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

use crate::commands::RemoteShell;
use crate::config::Config;
use crate::env::{EnvConfig, parse_env_specs, secret_key};
use crate::secret;
use crate::theme;
use crate::{env::workspace::file_groups::platform as native, persist::OutputPath};

/// Grace period given to still-running per-connection transfer tasks to
/// notice the (by now closed) `ssh` tunnel and finish their own cleanup
/// before the session directory is removed. See
/// `agent::drain_connection_tasks`.
const CONNECTION_DRAIN_GRACE_PERIOD: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(not(unix))]
const WINDOWS_REMOTE_UNSUPPORTED: &str = "`shine local` commands require this machine to be the \
    remote (Linux/macOS) side of a `shine ssh` session; Windows is currently supported as the \
    local side only";

#[cfg(unix)]
pub async fn handle_local_download(
    remote_source: &str,
    local_destination: Option<&str>,
    force: bool,
    dry_run: bool,
    use_scp: bool,
) -> Result<()> {
    remote_client::handle_download(remote_source, local_destination, force, dry_run, use_scp).await
}

#[cfg(not(unix))]
pub async fn handle_local_download(
    _remote_source: &str,
    _local_destination: Option<&str>,
    _force: bool,
    _dry_run: bool,
    _use_scp: bool,
) -> Result<()> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

#[cfg(unix)]
pub async fn handle_local_upload(
    local_source: &str,
    remote_destination: Option<&str>,
    force: bool,
    dry_run: bool,
    use_scp: bool,
) -> Result<()> {
    remote_client::handle_upload(local_source, remote_destination, force, dry_run, use_scp).await
}

#[cfg(not(unix))]
pub async fn handle_local_upload(
    _local_source: &str,
    _remote_destination: Option<&str>,
    _force: bool,
    _dry_run: bool,
    _use_scp: bool,
) -> Result<()> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

#[cfg(unix)]
pub async fn handle_local_status() -> Result<()> {
    remote_client::handle_status().await
}

#[cfg(unix)]
pub async fn request_direct_secrets(
    specs: &[String],
    argv: &[String],
) -> Result<BTreeMap<String, String>> {
    remote_client::request_direct_secrets(specs, argv).await
}

#[cfg(not(unix))]
pub async fn request_direct_secrets(
    _specs: &[String],
    _argv: &[String],
) -> Result<BTreeMap<String, String>> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

#[cfg(unix)]
pub async fn request_workspace_secrets(
    snapshot: crate::env::broker::WorkspaceSnapshot,
    argv: &[String],
) -> Result<BTreeMap<String, String>> {
    remote_client::request_workspace_secrets(snapshot, argv).await
}

#[cfg(unix)]
pub fn broker_session_available() -> bool {
    remote_client::session_available()
}

#[cfg(not(unix))]
pub fn broker_session_available() -> bool {
    false
}

#[cfg(unix)]
pub async fn describe_broker_workspace(
    snapshot: crate::env::broker::WorkspaceSnapshot,
    release: &[String],
    argv: &[String],
) -> Result<String> {
    remote_client::describe_workspace(snapshot, release, argv).await
}

#[cfg(not(unix))]
pub async fn describe_broker_workspace(
    _snapshot: crate::env::broker::WorkspaceSnapshot,
    _release: &[String],
    _argv: &[String],
) -> Result<String> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

#[cfg(not(unix))]
pub async fn request_workspace_secrets(
    _snapshot: crate::env::broker::WorkspaceSnapshot,
    _argv: &[String],
) -> Result<BTreeMap<String, String>> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

#[cfg(not(unix))]
pub async fn handle_local_status() -> Result<()> {
    bail!(WINDOWS_REMOTE_UNSUPPORTED)
}

/// Owns session resources from the first setup step, including early errors.
struct SshSession {
    directory: OutputPath,
    held: std::fs::File,
    context: Option<std::fs::File>,
    #[cfg(unix)]
    socket: Option<(u64, u64)>,
    listener_task: Option<tokio::task::JoinHandle<()>>,
    connections: agent::ConnectionTasks,
}

impl SshSession {
    async fn create(directory: OutputPath) -> Result<Self> {
        directory.verify()?;
        let parent = directory
            .resolved
            .parent()
            .context("SSH session has no parent")?;
        tokio::fs::create_dir_all(parent).await?;
        directory.verify()?;
        // Only arm cleanup after exclusive creation and pin the directory across SSH.
        std::fs::create_dir(&directory.resolved)?;
        let held = native::open_directory(&directory.resolved)?;
        let session = Self {
            directory,
            held,
            context: None,
            #[cfg(unix)]
            socket: None,
            listener_task: None,
            connections: agent::new_connection_tasks(),
        };
        session.verify()?;
        Ok(session)
    }

    fn verify(&self) -> Result<()> {
        self.directory.verify()?;
        let current = native::open_directory(&self.directory.resolved)?;
        anyhow::ensure!(
            native::directory_identity(&current)? == native::directory_identity(&self.held)?,
            "SSH session directory changed"
        );
        Ok(())
    }

    fn child(&self, name: &str) -> Result<OutputPath> {
        self.verify()?;
        self.directory
            .related(&self.directory.declared().join(name))
    }

    #[cfg(unix)]
    fn socket_id(&self) -> Result<(u64, u64)> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = std::fs::symlink_metadata(self.child("local.sock")?.resolved)?;
        anyhow::ensure!(meta.file_type().is_socket(), "SSH session socket changed");
        Ok((meta.dev(), meta.ino()))
    }

    fn cleanup(&mut self) -> Result<()> {
        self.verify()?;
        if let Some(held) = self.context.take() {
            let path = self.child("context.toml")?;
            anyhow::ensure!(
                native::path_identity(&path.resolved)? == native::identity(&held)?,
                "SSH session context changed"
            );
            std::fs::remove_file(path.resolved)?;
        }
        #[cfg(unix)]
        if let Some(id) = self.socket {
            anyhow::ensure!(self.socket_id()? == id, "SSH session socket changed");
            std::fs::remove_file(self.child("local.sock")?.resolved)?;
        }
        self.verify()?;
        std::fs::remove_dir(&self.directory.resolved)?;
        Ok(())
    }

    async fn shutdown(&mut self) {
        if let Some(listener) = self.listener_task.take() {
            listener.abort();
            let _ = listener.await;
        }
        agent::drain_connection_tasks(&self.connections, CONNECTION_DRAIN_GRACE_PERIOD).await;
    }
}

impl Drop for SshSession {
    fn drop(&mut self) {
        if let Some(listener) = &self.listener_task {
            listener.abort();
        }
        if let Ok(mut connections) = self.connections.try_lock() {
            connections.abort_all();
        }
        if let Err(error) = self.cleanup() {
            eprintln!(
                "Warning: could not clean SSH session {}: {}",
                crate::output::escape_controls(&self.directory.declared().display().to_string()),
                crate::output::escape_controls(&error.to_string())
            );
        }
    }
}

#[allow(clippy::too_many_arguments)] // Top-level handler mirrors the independently meaningful CLI switches.
pub async fn handle_ssh(
    config: &Config,
    remote_shell: RemoteShell,
    with: &[String],
    with_secret: &[String],
    secret_broker: bool,
    secret_broker_policy: &[PathBuf],
    allow_secret: &[String],
    trust_remote_session: bool,
    secret_broker_inspect: bool,
    secret_broker_enroll: bool,
    trust_remote_metadata: bool,
    secret_broker_update_policy: Option<&str>,
    args: &[String],
) -> Result<()> {
    let ParsedSshArgs {
        options: ssh_options,
        user_set_control_options,
        request_tty,
        host,
        remote_command,
    } = split_ssh_args(args)?;
    let session_id = uuid::Uuid::new_v4().to_string();
    let session_dir = config.shine_dir().join("run").join("ssh").join(&session_id);
    let output = (remote_shell != RemoteShell::Windows)
        .then(|| OutputPath::new(config.shine_dir(), &session_dir))
        .transpose()?;

    // Windows OpenSSH executes remote commands through cmd.exe by default.
    // Do not create the POSIX-only transfer channel there; the encoded
    // PowerShell command has no user-controlled syntax in cmd.exe.
    if remote_shell == RemoteShell::Windows {
        if secret_broker
            || !secret_broker_policy.is_empty()
            || !allow_secret.is_empty()
            || trust_remote_session
            || secret_broker_inspect
            || secret_broker_enroll
            || secret_broker_update_policy.is_some()
        {
            bail!("SSH secret broker requires the POSIX remote shell mode");
        }
        let forwarded_env = resolve_forwarded_env(config, with, with_secret).await?;
        let local_theme = theme::resolve_local_terminal_theme_for_injection();
        let wrapped_command = build_windows_wrapped_remote_command(
            &session_id,
            local_theme.map(theme::Theme::as_str),
            &forwarded_env,
            &remote_command,
            request_tty,
        )?;
        let mut cmd = tokio::process::Command::new("ssh");
        cmd.args(build_windows_ssh_invocation_args(
            &ssh_options,
            &host,
            &wrapped_command,
            remote_command.is_empty(),
        ));
        return finish_ssh_status(run_ssh_with_ctrl_c(&mut cmd).await?);
    }

    let token = uuid::Uuid::new_v4().to_string();
    let broker_session = broker::BrokerSession::prepare(
        config,
        &host,
        secret_broker,
        secret_broker_policy,
        allow_secret,
        trust_remote_session,
        secret_broker_inspect,
        secret_broker_enroll,
        trust_remote_metadata,
        secret_broker_update_policy,
    )
    .await?;

    let forwarded_env = resolve_forwarded_env(config, with, with_secret).await?;
    // An interrupt during the local terminal query exits with SIGINT. Query
    // before creating session resources which would otherwise need cleanup.
    let local_theme = theme::resolve_local_terminal_theme_for_injection();
    let mut session = SshSession::create(output.context("missing SSH session output")?)
        .await
        .with_context(|| format!("creating {}", session_dir.display()))?;
    // The remote host is always assumed Linux/macOS (see module docs), so
    // its socket is always a Unix socket regardless of the local platform.
    let remote_sock = format!("/tmp/.shine-ssh-{session_id}.sock");

    // Preserve the short declared spelling for Unix socket path limits.
    #[cfg(unix)]
    session.child("local.sock")?;
    let (listener, local_forward_target) = bind_local_listener(&session_dir).await?;
    #[cfg(unix)]
    {
        session.socket = Some(session.socket_id()?);
    }
    let session_local_dir = std::env::current_dir().context("reading current directory")?;

    // Reuse the interactive connection as a control master so the rsync/scp
    // child reconnects over it with no second authentication (ADR 0011). Skip
    // if the user already configured their own multiplexing, so we don't fight
    // their settings.
    let control_options = if user_set_control_options {
        None
    } else {
        Some(session_dir.join("ctl.sock"))
    };

    let context = std::sync::Arc::new(session_context::SessionContext {
        state: config.shine_dir().to_owned(),
        host: host.clone(),
        ssh_options: ssh_options.clone(),
        local_dir: session_local_dir.clone(),
        control_path: control_options.clone(),
    });
    let target = session.child("context.toml")?;
    context.save(&target).await?;
    session.verify()?;
    session.context = Some(native::open_read(&target.resolved)?);

    session.listener_task = Some(tokio::spawn(listener.serve(
        token.clone(),
        context.clone(),
        broker_session.clone(),
        session.connections.clone(),
    )));

    let wrapped_command = build_wrapped_remote_command(
        &session_id,
        &token,
        &remote_sock,
        local_theme.map(theme::Theme::as_str),
        &forwarded_env,
        &remote_command,
    );

    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(build_ssh_invocation_args(
        &ssh_options,
        &remote_sock,
        &local_forward_target,
        control_options.as_deref(),
        &host,
        &wrapped_command,
    ));

    // Racing against ctrl_c() (rather than just awaiting cmd.status()) is
    // what makes the cleanup below actually run on Ctrl-C: installing this
    // listener overrides SIGINT's default disposition for the process, so a
    // Ctrl-C no longer kills us before we get a chance to clean up. The ssh
    // child is in the same foreground process group and receives SIGINT
    // independently; we still await its exit so we don't race it.
    session.verify()?;
    if control_options.is_some() {
        session.child("ctl.sock")?;
    }
    let status = run_ssh_with_ctrl_c_broker(&mut cmd, broker_session.as_deref()).await;

    // Stop accepting new connections, then give any still-running transfer
    // a bounded chance to notice the tunnel is gone and run its own
    // cleanup before we remove the session directory out from under it.
    session.shutdown().await;
    drop(session);

    finish_ssh_status(status?)
}

async fn run_ssh_with_ctrl_c_broker(
    cmd: &mut tokio::process::Command,
    broker: Option<&broker::BrokerSession>,
) -> Result<std::process::ExitStatus> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if broker.is_some()
        && let Some(input) = broker::ssh_tty_input(&std::io::stdin())
            .context("preparing SSH terminal input for local broker interaction")?
    {
        cmd.stdin(input);
    }
    let mut child = cmd.spawn().context("failed to start ssh")?;
    if let Some(broker) = broker {
        broker.set_ssh_pid(child.id());
    }
    let mut wait = std::pin::pin!(child.wait());
    let result = tokio::select! {
        status = &mut wait => status,
        _ = tokio::signal::ctrl_c() => wait.await,
    }
    .context("failed to run ssh");
    if let Some(broker) = broker {
        broker.set_ssh_pid(None);
    }
    result
}

async fn run_ssh_with_ctrl_c(
    cmd: &mut tokio::process::Command,
) -> Result<std::process::ExitStatus> {
    let mut ssh_run = std::pin::pin!(cmd.status());
    tokio::select! {
        status = &mut ssh_run => status,
        _ = tokio::signal::ctrl_c() => ssh_run.await,
    }
    .context("failed to run ssh")
}

fn finish_ssh_status(status: std::process::ExitStatus) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::exit(128 + status.signal().unwrap_or(1));
    }
    #[cfg(not(unix))]
    std::process::exit(1);
}

/// Resolves only explicitly selected config values. Plaintext selection is
/// deliberately exact: unlike `shine env run --with`, it never falls through
/// to `<KEY>_SECRET`. Sending decrypted material to another host requires the
/// visibly distinct `--with-secret` opt-in.
async fn resolve_forwarded_env(
    config: &Config,
    with: &[String],
    with_secret: &[String],
) -> Result<BTreeMap<String, String>> {
    let plain_specs = parse_env_specs(with)?;
    let secret_specs = parse_env_specs(with_secret)?;
    let env = EnvConfig::from_config(config);
    let mut targets = BTreeSet::new();
    let mut resolved = BTreeMap::new();

    for spec in plain_specs {
        validate_forward_target(&spec.target, &mut targets)?;
        if spec.source.ends_with("_SECRET") {
            bail!(
                "--with does not inject secret storage key {}; use --with-secret with the base key instead",
                spec.source
            );
        }
        let value = env.get(&spec.source).with_context(|| {
            let encrypted = secret_key(&spec.source);
            if env.get(&encrypted).is_some() {
                format!(
                    "{} is stored as {encrypted}; use --with-secret {} to decrypt and inject it",
                    spec.source, spec.source
                )
            } else {
                format!("{} is not set in the active config [env]", spec.source)
            }
        })?;
        resolved.insert(spec.target, value.to_string());
    }

    let mut selected = Vec::new();
    for spec in secret_specs {
        validate_forward_target(&spec.target, &mut targets)?;
        if spec.source.ends_with("_SECRET") {
            bail!(
                "--with-secret expects a base key without the _SECRET suffix: {}",
                spec.source
            );
        }
        let encrypted = secret_key(&spec.source);
        let ciphertext = env
            .get(&encrypted)
            .with_context(|| format!("{encrypted} is not set in the active config [env]"))?;
        selected.push((spec.target, encrypted, ciphertext));
    }
    secret::review_identities(config, selected.iter().map(|(_, _, text)| *text))?;
    for (target, encrypted, ciphertext) in selected {
        let value = secret::decrypt_with_config(ciphertext, config)
            .await
            .with_context(|| format!("decrypting {encrypted}"))?;
        resolved.insert(target, value);
    }

    Ok(resolved)
}

fn validate_forward_target(target: &str, targets: &mut BTreeSet<String>) -> Result<()> {
    if RESERVED_REMOTE_ENV.contains(&target) {
        bail!("cannot override shine-managed SSH variable {target}");
    }
    if !targets.insert(target.to_string()) {
        bail!("duplicate target variable: {target}");
    }
    Ok(())
}

/// Binds the local end of the session's transfer channel and returns it
/// together with the target to embed in `ssh`'s `-R <remote-sock>:<target>`
/// argument.
#[cfg(unix)]
async fn bind_local_listener(
    session_dir: &std::path::Path,
) -> Result<(agent::LocalListener, String)> {
    let local_sock = session_dir.join("local.sock");
    let listener = tokio::net::UnixListener::bind(&local_sock)
        .with_context(|| format!("binding local transfer socket {}", local_sock.display()))?;
    Ok((
        agent::LocalListener::Unix(listener),
        local_sock.display().to_string(),
    ))
}

/// Windows lacks the mature, well-tested Unix-domain-socket support that
/// macOS/Linux have, so the local end uses a loopback TCP socket instead;
/// `ssh -R` supports mixing this with the remote's Unix-socket endpoint
/// (verified via `scripts/spike-ssh-forward-windows.ps1`).
#[cfg(windows)]
async fn bind_local_listener(
    _session_dir: &std::path::Path,
) -> Result<(agent::LocalListener, String)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .context("binding local transfer TCP listener")?;
    let port = listener
        .local_addr()
        .context("reading local TCP listener port")?
        .port();
    Ok((
        agent::LocalListener::Tcp(listener),
        format!("127.0.0.1:{port}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn session_cleanup_warning_encodes_paths_without_removing_replacements() {
        const CHILD: &str = "SHINE_TEST_SSH_CLEANUP_ROOT";
        if let Some(root) = std::env::var_os(CHILD) {
            let directory = PathBuf::from(root).join(if cfg!(unix) {
                "session\nFORGED\r\t\u{1b}"
            } else {
                "session中文"
            });
            let session = SshSession::create(
                OutputPath::new(directory.parent().unwrap(), &directory).unwrap(),
            )
            .await
            .unwrap();
            tokio::fs::remove_dir(&directory).await.unwrap();
            tokio::fs::write(&directory, b"replacement").await.unwrap();
            drop(session);
            assert_eq!(tokio::fs::read(&directory).await.unwrap(), b"replacement");
            return;
        }
        let root = crate::test_support::make_temp_dir("shine-session-warning").await;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh::tests::session_cleanup_warning_encodes_paths_without_removing_replacements",
                "--nocapture",
            ])
            .env(CHILD, &root)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
        assert!(stderr.starts_with("Warning: could not clean SSH session "));
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        if cfg!(unix) {
            assert!(stderr.contains(r"session\nFORGED\r\t\u{1b}"));
        }
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn mirror_ssh_cleanup_preserves_replaced_directory_and_unknown_files() {
        let root = crate::test_support::make_temp_dir("shine-session-identity").await;
        let dir = root.join("session");
        let session = SshSession::create(OutputPath::new(&root, &dir).unwrap())
            .await
            .unwrap();
        std::fs::rename(&dir, root.join("saved")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("context.toml"), b"keep").unwrap();
        assert!(session.verify().is_err());
        drop(session);
        assert_eq!(std::fs::read(dir.join("context.toml")).unwrap(), b"keep");
        let ctx = root.join("context");
        let mut session = SshSession::create(OutputPath::new(&root, &ctx).unwrap())
            .await
            .unwrap();
        let path = ctx.join("context.toml");
        std::fs::write(&path, b"owned").unwrap();
        session.context = Some(native::open_read(&path).unwrap());
        #[cfg(unix)]
        std::fs::remove_file(&path).unwrap();
        #[cfg(windows)]
        std::fs::rename(&path, root.join("previous")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        drop(session);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        let other = root.join("other");
        let session = SshSession::create(OutputPath::new(&root, &other).unwrap())
            .await
            .unwrap();
        std::fs::write(other.join("extra"), b"user").unwrap();
        std::fs::write(other.join("ctl.sock"), b"replacement").unwrap();
        drop(session);
        assert_eq!(std::fs::read(other.join("extra")).unwrap(), b"user");
        assert_eq!(
            std::fs::read(other.join("ctl.sock")).unwrap(),
            b"replacement"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mirror_ssh_cleanup_rechecks_the_mirror_after_command_exit() {
        let root = crate::test_support::make_temp_dir("shine-session-rebind").await;
        let dir = root.join("session");
        let session = SshSession::create(OutputPath::new(&root, &dir).unwrap())
            .await
            .unwrap();
        std::os::unix::fs::symlink(&dir, root.join("overlay")).unwrap();
        drop(session);
        assert!(dir.is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn session_creation_preserves_an_existing_directory() {
        let directory = crate::test_support::make_temp_dir("shine-session-collision").await;
        let keep = directory.join("keep");
        tokio::fs::write(&keep, b"user contents").await.unwrap();
        assert!(
            SshSession::create(OutputPath::new(directory.parent().unwrap(), &directory).unwrap())
                .await
                .is_err()
        );
        assert_eq!(tokio::fs::read(keep).await.unwrap(), b"user contents");
        tokio::fs::remove_dir_all(directory).await.unwrap();
    }

    #[test]
    fn splits_options_host_and_remote_command() {
        let check = |args: &[&str], options: &[&str], command: &[&str]| {
            let argv: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
            let parsed = split_ssh_args(&argv).unwrap();
            assert_eq!(parsed.options, options, "{args:?}");
            assert_eq!(parsed.host, "dev", "{args:?}");
            assert_eq!(parsed.remote_command, command, "{args:?}");
        };
        check(&["dev"], &[], &[]);
        check(&["dev", "ls", "-la"], &[], &["ls", "-la"]);
        check(&["-p", "2222", "dev"], &["-p", "2222"], &[]);
        check(&["-p2222", "dev"], &["-p2222"], &[]);
        check(
            &["-o", "ProxyJump=bastion", "dev"],
            &["-o", "ProxyJump=bastion"],
            &[],
        );
        check(&["-vvv", "dev"], &["-vvv"], &[]);
        check(&["--", "dev", "ls"], &[], &["ls"]);
    }

    #[test]
    fn no_destination_is_an_error() {
        assert!(split_ssh_args(&[]).is_err());
    }

    #[test]
    fn dangling_value_option_is_an_error() {
        assert!(split_ssh_args(&["-p".to_string()]).is_err());
    }

    #[cfg(unix)]
    #[track_caller]
    fn wrapped_stdout(wrapped: &str) -> String {
        let output = std::process::Command::new("sh")
            .args(["-c", wrapped])
            .output()
            .expect("failed to run sh");
        assert!(output.status.success(), "stderr: {:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_command_round_trips_through_a_real_shell() {
        // Exercises the full nested-quoting composition end to end: run the
        // wrapped command through `sh -c` and check the remote command's
        // stdout, rather than reasoning about escaping by hand.
        let wrapped = build_wrapped_remote_command(
            "sid",
            "tok",
            "/dev/null",
            None,
            &BTreeMap::new(),
            &["echo".to_string(), "it's a test".to_string()],
        );
        let stdout = wrapped_stdout(&wrapped);
        assert_eq!(stdout.trim_end(), "it's a test");
    }

    #[test]
    fn ssh_invocation_args_keep_user_options_verbatim_and_ahead_of_our_own() {
        let args = vec!["-J".to_string(), "bastion".to_string()];
        let ParsedSshArgs {
            options: parsed_options,
            host,
            ..
        } = split_ssh_args(&[args.clone(), vec!["dev".to_string()]].concat()).unwrap();

        let invocation = build_ssh_invocation_args(
            &parsed_options,
            "/tmp/.shine-ssh-sid.sock",
            "/tmp/shine-ssh-sid/local.sock",
            None,
            &host,
            "wrapped-command",
        );

        assert_eq!(
            invocation,
            vec![
                "-J",
                "bastion",
                "-t",
                "-R",
                "/tmp/.shine-ssh-sid.sock:/tmp/shine-ssh-sid/local.sock",
                "dev",
                "wrapped-command",
            ]
        );
    }

    #[test]
    fn windows_ssh_invocation_has_no_transfer_or_posix_wrapper() {
        let invocation = build_windows_ssh_invocation_args(
            &["-p".to_string(), "2222".to_string()],
            "windows-host",
            "powershell.exe -NoProfile -EncodedCommand QQ==",
            true,
        );

        assert_eq!(
            invocation,
            vec![
                "-p",
                "2222",
                "-t",
                "windows-host",
                "powershell.exe -NoProfile -EncodedCommand QQ==",
            ]
        );
        assert!(!invocation.iter().any(|arg| arg == "-R"));
        assert!(!invocation.iter().any(|arg| arg.contains("env ")));
        assert!(!invocation.iter().any(|arg| arg.contains("sh -c")));
        for option in ["-t", "-T", "-tt"] {
            assert_eq!(
                build_windows_ssh_invocation_args(&[option.into()], "host", "wrapped", false),
                [option, "-oRequestTTY=no", "host", "wrapped"]
            );
        }
    }

    #[test]
    fn ssh_invocation_args_inject_control_master_when_control_path_given() {
        let ParsedSshArgs {
            options: parsed_options,
            host,
            ..
        } = split_ssh_args(&["dev".to_string()]).unwrap();
        let invocation = build_ssh_invocation_args(
            &parsed_options,
            "/tmp/.shine-ssh-sid.sock",
            "/tmp/shine-ssh-sid/local.sock",
            Some(std::path::Path::new("/tmp/shine-ssh-sid/ctl.sock")),
            &host,
            "wrapped-command",
        );

        assert_eq!(
            invocation,
            vec![
                "-o",
                "ControlPersist=no",
                "-o",
                "ControlMaster=auto",
                "-o",
                "ControlPath=/tmp/shine-ssh-sid/ctl.sock",
                "-t",
                "-R",
                "/tmp/.shine-ssh-sid.sock:/tmp/shine-ssh-sid/local.sock",
                "dev",
                "wrapped-command",
            ]
        );
    }

    #[test]
    fn ssh_invocation_args_preserve_repeated_o_options_in_order() {
        let args = vec![
            "-o".to_string(),
            "ProxyJump=bastion".to_string(),
            "-o".to_string(),
            "ServerAliveInterval=30".to_string(),
            "dev".to_string(),
            "ls".to_string(),
            "-la".to_string(),
        ];
        let ParsedSshArgs {
            options: parsed_options,
            host,
            remote_command: command,
            ..
        } = split_ssh_args(&args).unwrap();
        assert_eq!(command, vec!["ls", "-la"]);

        let invocation = build_ssh_invocation_args(
            &parsed_options,
            "/tmp/.shine-ssh-sid.sock",
            "/tmp/shine-ssh-sid/local.sock",
            None,
            &host,
            "wrapped-command",
        );

        // The user's repeated -o options must appear verbatim, in order, and
        // ahead of our own -t/-R/host/command — never reordered or merged.
        assert_eq!(
            invocation,
            vec![
                "-o",
                "ProxyJump=bastion",
                "-o",
                "ServerAliveInterval=30",
                "-t",
                "-R",
                "/tmp/.shine-ssh-sid.sock:/tmp/shine-ssh-sid/local.sock",
                "dev",
                "wrapped-command",
            ]
        );
    }

    #[test]
    fn wrapped_command_defaults_to_login_shell_without_theme() {
        let wrapped = build_wrapped_remote_command(
            "sid",
            "tok",
            "/tmp/.shine-ssh-sid.sock",
            None,
            &BTreeMap::new(),
            &[],
        );
        assert!(wrapped.contains(r#"exec "$SHELL" -l"#));
        assert!(!wrapped.contains("SHINE_TERMINAL_THEME"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_shell_removes_only_its_original_socket_and_preserves_status() {
        use std::fs;
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        let root = PathBuf::from("/tmp").join(format!("ssh-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let socket = root.join("remote.sock");
        let shell = root.join("login");
        fs::write(&shell, "#!/bin/sh\n[ \"$1\" = -l ] && exit 37\nexit 1\n").unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).unwrap();
        let run = |args: &[String]| {
            let wrapped = build_wrapped_remote_command(
                "sid",
                "tok",
                socket.to_str().unwrap(),
                None,
                &BTreeMap::new(),
                args,
            );
            std::process::Command::new("sh")
                .args(["-c", &wrapped])
                .current_dir(&root)
                .env("SHELL", &shell)
                .output()
                .unwrap()
        };
        for args in [vec![], vec!["sh".into(), "-c".into(), "exit 37".into()]] {
            let _listener = UnixListener::bind(&socket).unwrap();
            let output = run(&args);
            assert_eq!(output.status.code(), Some(37), "{output:?}");
            assert!(
                output.stdout.is_empty() && output.stderr.is_empty(),
                "{output:?}"
            );
            assert!(!socket.exists());
        }
        let _replacement = UnixListener::bind(root.join("other")).unwrap();
        for replace in [
            "mv other remote.sock",
            "mv remote.sock saved && ln -s saved remote.sock",
            "rm remote.sock && echo keep > remote.sock",
        ] {
            let _listener = UnixListener::bind(&socket).unwrap();
            let output = run(&["sh".into(), "-c".into(), replace.into()]);
            assert!(output.status.success(), "{output:?}");
            assert!(socket.exists(), "{replace}");
            fs::remove_file(&socket).unwrap();
        }
        let _late = UnixListener::bind(root.join("late")).unwrap();
        let output = run(&["mv".into(), "late".into(), "remote.sock".into()]);
        assert!(output.status.success() && socket.exists(), "{output:?}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wrapped_command_injects_quoted_theme_var_when_present() {
        let wrapped = build_wrapped_remote_command(
            "sid",
            "tok",
            "/tmp/.shine-ssh-sid.sock",
            Some("dark"),
            &BTreeMap::new(),
            &[],
        );
        assert!(wrapped.contains("SHINE_TERMINAL_THEME='dark'"));
        // Must appear inside the `env ...` prefix, before the `sh -c` handoff.
        assert!(
            wrapped.find("SHINE_TERMINAL_THEME").unwrap() < wrapped.find("sh -c").unwrap(),
            "theme var must be part of the env prefix: {wrapped}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_command_theme_injection_round_trips_through_a_real_shell() {
        // Same rationale as wrapped_command_round_trips_through_a_real_shell:
        // verify the quoting composition by actually running it, rather than
        // reasoning about escaping by hand.
        let wrapped = build_wrapped_remote_command(
            "sid",
            "tok",
            "/dev/null",
            Some("dark"),
            &BTreeMap::new(),
            &["printenv".to_string(), "SHINE_TERMINAL_THEME".to_string()],
        );
        let stdout = wrapped_stdout(&wrapped);
        assert_eq!(stdout.trim_end(), "dark");
    }

    #[cfg(unix)]
    #[test]
    fn wrapped_command_forwarded_env_round_trips_special_characters() {
        let forwarded = BTreeMap::from([(
            "REMOTE_VALUE".to_string(),
            "space ' quote $dollar\nand newline".to_string(),
        )]);
        let wrapped = build_wrapped_remote_command(
            "sid",
            "tok",
            "/dev/null",
            None,
            &forwarded,
            &["printenv".to_string(), "REMOTE_VALUE".to_string()],
        );
        let stdout = wrapped_stdout(&wrapped);
        assert_eq!(stdout, "space ' quote $dollar\nand newline\n");
    }

    #[test]
    fn windows_wrapped_command_decodes_special_values_and_command_argv() {
        let forwarded = BTreeMap::from([(
            "REMOTE_VALUE".to_string(),
            "space ' quote \" $dollar & amp % percent ! bang\nand newline".to_string(),
        )]);
        let wrapped = build_windows_wrapped_remote_command(
            "sid",
            Some("dark"),
            &forwarded,
            &[
                "C:\\Program Files\\tool.exe".to_string(),
                "one ' $ & % !".to_string(),
            ],
            false,
        )
        .unwrap();

        assert!(!wrapped.contains("REMOTE_VALUE"));
        assert!(!wrapped.contains("$dollar"));
        let bootstrap = decode_windows_bootstrap(&wrapped);
        let encoded = bootstrap
            .split(" -EncodedCommand '")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap();
        let script = decode_powershell_script(encoded);
        assert!(!bootstrap.contains("REMOTE_VALUE"));
        assert!(!bootstrap.contains("$dollar"));
        assert!(bootstrap.contains("Get-Command pwsh.exe"));
        assert!(bootstrap.contains("else { 'powershell.exe' }"));
        assert!(bootstrap.contains("& $shell -NoProfile -EncodedCommand"));
        assert!(bootstrap.contains("exit $code"));
        assert!(script.contains("$env:SHINE_SSH_SESSION = 'sid'"));
        assert!(script.contains("$env:SHINE_TERMINAL_THEME = 'dark'"));
        assert!(script.contains(
            "$env:REMOTE_VALUE = 'space '' quote \" $dollar & amp % percent ! bang\nand newline'"
        ));
        assert!(script.contains("& 'C:\\Program Files\\tool.exe' 'one '' $ & % !'"));
        assert!(script.contains("exit $LASTEXITCODE"));
    }

    fn decode_windows_bootstrap(command: &str) -> String {
        let encoded = command.split_once("FromBase64String('").unwrap().1;
        decode_powershell_script(encoded.split_once('\'').unwrap().0)
    }

    fn decode_powershell_script(encoded: &str) -> String {
        let bytes = BASE64.decode(encoded).unwrap();
        let units = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn windows_wrapped_command_uses_no_exit_for_interactive_session() {
        let wrapped =
            build_windows_wrapped_remote_command("sid", None, &BTreeMap::new(), &[], false)
                .unwrap();
        let bootstrap = decode_powershell_script(wrapped.rsplit_once(' ').unwrap().1);
        assert!(bootstrap.contains("& $shell -NoExit -EncodedCommand "));
        assert!(!bootstrap.contains("& $shell -NoProfile"));
    }

    #[test]
    fn windows_wrapped_command_selects_shell_before_running_payload() {
        let wrapped = build_windows_wrapped_remote_command(
            "sid",
            None,
            &BTreeMap::new(),
            &["exit".to_string(), "7".to_string()],
            false,
        )
        .unwrap();

        assert!(wrapped.ends_with("; exit $LASTEXITCODE"));
        let bootstrap = decode_windows_bootstrap(&wrapped);
        assert!(bootstrap.contains("Get-Command pwsh.exe -CommandType Application"));
        assert!(bootstrap.contains("$pwsh.Source"));
        assert!(bootstrap.contains("else { 'powershell.exe' }"));
        assert_eq!(bootstrap.matches("& $shell").count(), 1);
        assert!(!wrapped.contains("&&"));
        assert!(!wrapped.contains("||"));
    }

    #[test]
    fn windows_explicit_tty_keeps_the_command_opaque_without_loading_a_profile() {
        let wrapped = build_windows_wrapped_remote_command(
            "sid",
            None,
            &BTreeMap::new(),
            &["hostname".into()],
            true,
        )
        .unwrap();
        let encoded = wrapped
            .strip_prefix("powershell.exe -NoProfile -EncodedCommand ")
            .unwrap();
        let bootstrap = decode_powershell_script(encoded);
        assert!(bootstrap.contains("& $shell -NoProfile -EncodedCommand "));
        assert!(!bootstrap.contains("-NoExit"));
    }

    #[test]
    #[cfg(windows)]
    fn windows_remote_command_preserves_native_status_through_each_login_shell() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        let wrapped = build_windows_wrapped_remote_command(
            "sid",
            None,
            &BTreeMap::new(),
            &["cmd.exe", "/d", "/c", "echo ran&&exit /b 37"].map(String::from),
            false,
        )
        .unwrap();
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/s", "/c"])
            .raw_arg(format!(r#""{wrapped}""#));
        let mut ps = Command::new("powershell.exe");
        ps.args(["-NoProfile", "-NonInteractive", "-Command", &wrapped]);
        for shell in [&mut cmd, &mut ps] {
            let output = shell.output().unwrap();
            assert_eq!(output.status.code(), Some(37), "{output:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ran");
        }
    }

    #[test]
    fn windows_wrapped_command_rejects_nul_values() {
        let forwarded = BTreeMap::from([("REMOTE_VALUE".to_string(), "bad\0value".to_string())]);
        let error =
            build_windows_wrapped_remote_command("sid", None, &forwarded, &[], false).unwrap_err();
        assert!(error.to_string().contains("NUL"));
    }

    fn forwarding_config(entries: &[(&str, &str)]) -> Config {
        let dir = std::env::temp_dir().join(format!("shine-ssh-env-{}", uuid::Uuid::new_v4()));
        let mut config = Config::new_for_test(&dir);
        for &(key, value) in entries {
            config.env.insert(key.into(), value.into());
        }
        config
    }

    #[tokio::test]
    async fn forwarded_plain_env_uses_exact_key_and_alias() {
        let config = forwarding_config(&[
            ("LOCAL_NAME", "local value"),
            ("LOCAL_NAME_SECRET", "encrypted value"),
        ]);

        let resolved = resolve_forwarded_env(&config, &["LOCAL_NAME=REMOTE_NAME".to_string()], &[])
            .await
            .unwrap();

        assert_eq!(
            resolved.get("REMOTE_NAME").map(String::as_str),
            Some("local value")
        );
    }

    #[tokio::test]
    async fn forwarded_plain_env_requires_explicit_secret_opt_in() {
        let config = forwarding_config(&[("API_TOKEN_SECRET", "ciphertext")]);

        let error = resolve_forwarded_env(&config, &["API_TOKEN".to_string()], &[])
            .await
            .unwrap_err();

        assert!(error.to_string().contains("use --with-secret API_TOKEN"));
    }

    #[tokio::test]
    async fn forwarded_secret_requires_base_key_and_encrypted_storage() {
        let config =
            forwarding_config(&[("API_TOKEN", "plaintext"), ("OTHER_SECRET", "ciphertext")]);

        let plaintext_only = resolve_forwarded_env(&config, &[], &["API_TOKEN".to_string()])
            .await
            .unwrap_err();
        assert!(
            plaintext_only
                .to_string()
                .contains("API_TOKEN_SECRET is not set")
        );

        let suffixed = resolve_forwarded_env(&config, &[], &["OTHER_SECRET".to_string()])
            .await
            .unwrap_err();
        assert!(
            suffixed
                .to_string()
                .contains("expects a base key without the _SECRET suffix")
        );
    }

    #[tokio::test]
    async fn forwarded_env_rejects_duplicate_and_reserved_targets() {
        let config = forwarding_config(&[("ONE", "1"), ("TWO", "2")]);

        let duplicate = resolve_forwarded_env(
            &config,
            &["ONE=REMOTE".to_string(), "TWO=REMOTE".to_string()],
            &[],
        )
        .await
        .unwrap_err();
        assert!(
            duplicate
                .to_string()
                .contains("duplicate target variable: REMOTE")
        );

        let reserved = resolve_forwarded_env(&config, &["ONE=SHINE_SSH_TOKEN".to_string()], &[])
            .await
            .unwrap_err();
        assert!(
            reserved
                .to_string()
                .contains("cannot override shine-managed SSH variable SHINE_SSH_TOKEN")
        );
    }
}
