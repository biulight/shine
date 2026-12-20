//! Per-session context captured at `shine ssh` time and consulted by the
//! local transfer agent to reconstruct an equivalent connection for the
//! `rsync`/`scp` child (see ADR 0011).
//!
//! Every field here is **local-trusted**: `host`/`ssh_options` come from the
//! user's own `shine ssh` argv (`split_ssh_args`), `local_dir` from the launch
//! cwd, and `control_path` from a socket path shine itself chose. None of it
//! ever originates from the wire, which is why it — and only it — is allowed
//! to shape the `ssh`/`rsync -e` reconnection arguments (a wire-supplied value
//! reaching `-e`/`-o` would be a local command-execution vector).

use crate::persist::OutputPath;
use anyhow::Context;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionContext {
    /// The local runtime selected at session creation. Never supplied by the peer
    /// or taken from the reconnect file.
    #[serde(skip)]
    pub(crate) state: PathBuf,
    /// ssh destination exactly as the user gave it (alias or `user@host`).
    pub host: String,
    /// The user's own ssh options, verbatim and in order. Only ever used to
    /// reconnect; never mixed with wire input.
    #[serde(default)]
    pub ssh_options: Vec<String>,
    /// Absolute local working directory captured at `shine ssh` time; the base
    /// against which wire-supplied local paths are resolved.
    pub local_dir: PathBuf,
    /// ControlPath socket for reusing the interactive master connection, when
    /// shine enabled multiplexing (`None` if the user set their own multiplex
    /// options, so we left theirs untouched).
    #[serde(default)]
    pub control_path: Option<PathBuf>,
}

impl SessionContext {
    pub(super) async fn save(&self, output: &OutputPath) -> Result<()> {
        let bytes =
            toml::to_string_pretty(self).context("failed to serialize ssh session context")?;
        output
            .clone()
            .write(bytes.into_bytes(), false, true)
            .await
            .context("failed to write ssh session context")
    }

    #[cfg(test)]
    async fn load(session_dir: &std::path::Path) -> Result<Self> {
        let path = session_dir.join("context.toml");
        let content = tokio::fs::read_to_string(&path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&content).context("parsing ssh session context")
    }
}

// Only this spelling lets the receiver check a specific child of a directory.
pub(super) fn transfer_basename(source: &str) -> Option<&std::ffi::OsStr> {
    let name = source.rsplit('/').next()?;
    if matches!(name, "" | "." | "..") || name.contains(['*', '?', '[', '\\']) {
        return None;
    }
    Path::new(name).file_name().filter(|part| *part == name)
}

// Check on the receiving machine. A transfer can target a directory or an
// existing file, including a link that SCP may follow and truncate.
pub(super) fn transfer_outputs(state: &Path, dest: &Path, source: &str) -> Result<Vec<PathBuf>> {
    use crate::persist::{check_output_directory, check_output_tree};
    let check = |path: &Path| -> Result<PathBuf> {
        if path.is_dir() || path.file_name().is_none() {
            return check_output_tree(state, path);
        }
        let output = crate::persist::external_output(state, path)?;
        match std::fs::symlink_metadata(&output.resolved) {
            Ok(_) => {
                let target = std::fs::canonicalize(path)?;
                crate::env::workspace::file_groups::platform::path_identity(&target)?;
                Ok(crate::persist::external_output(state, &target)?.resolved)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(output.resolved),
            Err(error) => Err(error.into()),
        }
    };
    // A literal source copied into an existing directory writes below its
    // basename. Globs and trailing slashes can select multiple children.
    if dest.is_dir()
        && let Some(name) = transfer_basename(source)
    {
        return Ok(vec![
            check_output_directory(state, dest, std::iter::empty())?,
            check(&dest.join(name))?,
        ]);
    }
    Ok(vec![check(dest)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn f16_recursive_transfer_rejects_file_group_lock_roots_and_aliases() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-transfer-lock-directory").await;
        let state = root.join("state");
        let locks = root.join("shine-file-group-locks-123");
        let ordinary = root.join("ordinary");
        let alias = root.join("alias");
        let declared = root.join("shine-file-group-locks-456");
        fs::create_dir(&locks).unwrap();
        fs::create_dir(&ordinary).unwrap();
        crate::test_support::link_directory(&locks, &alias);
        crate::test_support::link_directory(&ordinary, &declared);
        let name = "a".repeat(64);
        let path = locks.join(&name);
        let held = fs::File::create(&path).unwrap();
        held.try_lock().unwrap();
        fs::write(ordinary.join(&name), "ordinary").unwrap();
        transfer_outputs(&state, &ordinary, "/data/").unwrap();
        transfer_outputs(&state, &ordinary, &name).unwrap();
        for dest in [&locks, &alias, &declared] {
            for source in ["/data/", "/data/*"] {
                let result = transfer_outputs(&state, dest, source);
                assert!(result.is_err(), "{source} -> {dest:?}: {result:?}");
                assert!(result.unwrap_err().to_string().contains("reserved"));
            }
        }
        let probe = fs::File::options().write(true).open(path).unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop((held, probe));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn f16_recursive_transfer_protects_account_files_with_detached_runtime() {
        use std::fs;
        let _guard = crate::test_support::env_lock();
        let root = std::env::temp_dir().join(format!("shine-transfer-{}", uuid::Uuid::new_v4()));
        let state = root.join("runtime");
        let home = root.join("home");
        let account = home.join(".shine");
        let profiles = root.join("profiles");
        fs::create_dir_all(&account).unwrap();
        fs::create_dir(&profiles).unwrap();
        crate::test_support::link_directory(&profiles, &account.join("profile"));
        crate::test_support::link_directory(&account, &root.join("alias"));
        // SAFETY: the shared environment guard serializes and restores these changes.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::remove_var("SUDO_USER");
        }
        let lock = account.join("sys-profile.lock");
        let held = fs::File::create(&lock).unwrap();
        held.try_lock().unwrap();
        transfer_outputs(&state, &account, "/data/notes").unwrap();
        transfer_outputs(&state, &profiles, "/data/notes").unwrap();
        let downloads = account.join("downloads");
        fs::create_dir(&downloads).unwrap();
        transfer_outputs(&state, &downloads, "/data/*").unwrap();
        for target in [&account, &home, &root.join("alias"), &profiles] {
            for source in ["/data/*.lock", "/data/"] {
                let result = transfer_outputs(&state, target, source);
                assert!(
                    result.unwrap_err().to_string().contains("reserved"),
                    "{source} -> {target:?}"
                );
            }
        }
        let probe = fs::File::options().write(true).open(lock).unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop((held, probe));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn mirror_transfer_checks_named_children_and_recursive_targets() {
        let root = crate::test_support::make_temp_dir("shine-transfer-dest").await;
        let state = root.join("state");
        std::fs::create_dir_all(state.join("overlay")).unwrap();
        assert!(transfer_outputs(&state, &state, "/data/overlay").is_err());
        assert!(transfer_outputs(&state, &state, "/data/config-write.lock").is_err());
        assert!(transfer_outputs(&state, &state.join("self-install.lock"), "/data/x").is_err());
        assert!(transfer_outputs(&state, &state, "/data/").is_err());
        assert!(transfer_outputs(&state, &root, "/data/*").is_err());
        assert!(transfer_outputs(&state, &root, "/data/safe").is_ok());
        #[cfg(unix)]
        {
            std::fs::write(state.join("overlay/test"), b"keep").unwrap();
            std::os::unix::fs::symlink(state.join("overlay/test"), root.join("linked")).unwrap();
            assert!(transfer_outputs(&state, &root, "/data/linked").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn round_trips_through_toml() {
        let dir = crate::test_support::make_temp_dir("shine-session-context").await;
        let ctx = SessionContext {
            state: PathBuf::new(),
            host: "dev".to_string(),
            ssh_options: vec!["-p".to_string(), "2222".to_string()],
            local_dir: PathBuf::from("/home/u/proj"),
            control_path: Some(PathBuf::from("/home/u/.shine/run/ssh/abc/ctl.sock")),
        };
        ctx.save(&OutputPath::new(&dir, &dir.join("context.toml")).unwrap())
            .await
            .unwrap();
        let loaded = SessionContext::load(&dir).await.unwrap();
        assert_eq!(ctx, loaded);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }
}
