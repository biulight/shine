//! Shared ciphertext encoding, temporary files, and subprocess helpers for
//! the external `gpg` and `age` CLIs. Base64 is handled in process.

use crate::{env::workspace::file_groups::platform as native, persist::OutputPath};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use std::path::Path;

pub(super) fn decode_base64(encoded_secret: &str) -> Result<Vec<u8>> {
    // Accept wrapped/copy-pasted ciphertext, but never ignore non-whitespace garbage.
    // Decode completely before writing so malformed input cannot leave partial ciphertext.
    let normalized: Vec<u8> = encoded_secret
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    BASE64
        .decode(normalized)
        .context("secret is not valid base64")
}

pub(crate) fn encode_base64_single_line(input: &[u8]) -> String {
    BASE64.encode(input)
}

/// Read credential subprocess output without retaining unbounded data or diagnostics.
pub(crate) async fn read_bytes_output(
    mut child: tokio::process::Child,
    limit: usize,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    use tokio::io::AsyncReadExt;
    let stdout = child.stdout.take().context("opening secret output")?;
    let stderr = child.stderr.take();
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    let result = tokio::try_join!(
        async {
            stdout
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .await?;
            anyhow::ensure!(bytes.len() <= limit, "secret output exceeds size limit");
            Ok::<_, anyhow::Error>(())
        },
        async {
            if let Some(mut stderr) = stderr {
                tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await?;
            }
            Ok::<_, anyhow::Error>(())
        }
    );
    if let Err(error) = result {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(error);
    }
    anyhow::ensure!(
        child.wait().await?.success(),
        "secret operation failed or was cancelled"
    );
    Ok(bytes)
}

pub(crate) async fn write_stdin_and_read_bytes(
    mut child: tokio::process::Child,
    input: &[u8],
    limit: usize,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stdin = child.stdin.take().context("opening secret input")?;
    let stdout = child.stdout.take().context("opening secret output")?;
    let stderr = child.stderr.take();
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    // Retain the child here so any pipe failure can terminate and reap it.
    let result = tokio::try_join!(
        async move {
            stdin
                .write_all(input)
                .await
                .context("writing secret input")?;
            drop(stdin);
            Ok::<_, anyhow::Error>(())
        },
        async {
            stdout
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .await?;
            anyhow::ensure!(bytes.len() <= limit, "secret output exceeds size limit");
            Ok::<_, anyhow::Error>(())
        },
        async {
            if let Some(mut stderr) = stderr {
                tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await?;
            }
            Ok::<_, anyhow::Error>(())
        },
        async { Ok::<_, anyhow::Error>(child.wait().await?) }
    );
    match result {
        Ok(((), (), (), status)) => {
            anyhow::ensure!(status.success(), "secret operation failed or was cancelled");
            Ok(bytes)
        }
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(error)
        }
    }
}

pub(crate) async fn write_stdin_and_wait(
    mut child: tokio::process::Child,
    input: &[u8],
) -> Result<std::process::Output> {
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

    async fn read_output(stream: Option<impl AsyncRead + Unpin>) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            stream.read_to_end(&mut bytes).await?;
        }
        Ok(bytes)
    }

    let mut stdin = child.stdin.take().context("opening child stdin")?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // Encryption can produce output before consuming the complete plaintext.
    // Drain both output pipes while writing, including waiting for stdin EOF.
    let result = tokio::try_join!(
        async move {
            stdin.write_all(input).await?;
            drop(stdin);
            Ok::<_, std::io::Error>(())
        },
        read_output(stdout),
        read_output(stderr),
        child.wait(),
    );
    match result {
        Ok(((), stdout, stderr, status)) => Ok(std::process::Output {
            status,
            stdout,
            stderr,
        }),
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(error).context("communicating with encryption process")
        }
    }
}

/// Bounded, zeroizing output for data-key unwraps. Only explicitly interactive
/// phone diagnostics are forwarded, incrementally and under the same byte limit.
pub(crate) async fn read_key_output(
    mut child: tokio::process::Child,
    terminal_diagnostics: bool,
) -> Result<String> {
    use tokio::io::AsyncReadExt;
    use zeroize::Zeroizing;
    async fn bounded(
        reader: impl tokio::io::AsyncRead + Unpin,
        limit: usize,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(limit + 1));
        reader
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .await?;
        anyhow::ensure!(bytes.len() <= limit, "hybrid unwrap output exceeds limit");
        Ok(bytes)
    }
    let stdout = child.stdout.take().context("opening unwrap output")?;
    let stderr = child.stderr.take();
    let result = tokio::try_join!(bounded(stdout, 96), async {
        if let Some(mut stderr) = stderr {
            if !terminal_diagnostics && crate::proc::preparing_proxy() {
                return bounded(stderr, 65536).await.map(Some);
            }
            let mut buffer = Zeroizing::new([0u8; 4096]);
            let mut remaining = 65536;
            loop {
                let capacity = buffer.len().min(remaining + 1);
                let count = stderr.read(&mut buffer[..capacity]).await?;
                if count == 0 {
                    break;
                }
                anyhow::ensure!(count <= remaining, "hybrid unwrap output exceeds limit");
                remaining -= count;
                if terminal_diagnostics {
                    use std::io::Write;
                    std::io::stderr().write_all(&buffer[..count])?;
                }
            }
        }
        Ok::<_, anyhow::Error>(None)
    });
    let (bytes, diagnostics) = match result {
        Ok(output) => output,
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(error);
        }
    };
    if !child.wait().await?.success() {
        if let Some(stderr) = diagnostics {
            crate::proc::check_proxy_failure(&stderr)?;
        }
        anyhow::bail!("hybrid unwrap failed or was cancelled; no other backend was attempted");
    }
    Ok(std::str::from_utf8(&bytes)
        .context("invalid hybrid key text")?
        .to_owned())
}

/// Bind the selected runtime and temp directory before probing a backend.
/// Write through the exclusive creation handle, never reopen by path for writing.
pub(super) struct TempFile {
    output: OutputPath,
    // An unlinked inode may be reused immediately if no handle pins it.
    held: std::fs::File,
}

impl TempFile {
    pub(super) fn plan(state: &Path, prefix: &str) -> Result<OutputPath> {
        let name = format!("{prefix}-{}", uuid::Uuid::new_v4());
        OutputPath::new(state, &std::env::temp_dir().join(name))
    }

    pub(super) async fn stage(output: OutputPath, encoded: &str) -> Result<Self> {
        use tokio::io::AsyncWriteExt;
        let decoded = decode_base64(encoded)?;
        output.verify()?;
        let file =
            native::create_private(&output.resolved).context("creating private ciphertext file")?;
        let temp = Self { held: file, output };
        let mut file = tokio::fs::File::from_std(temp.held.try_clone()?);
        file.write_all(&decoded).await?;
        file.flush().await?;
        drop(file);
        temp.verify_at(temp.path())?;
        // Windows readers may deny write sharing. Retain only a read handle
        // while the external tool is running, without losing the original identity.
        #[cfg(windows)]
        let temp = {
            let mut temp = temp;
            let read = native::open_read(temp.path())?;
            anyhow::ensure!(
                native::identity(&read)? == native::identity(&temp.held)?,
                "temporary ciphertext file changed"
            );
            temp.held = read;
            temp
        };
        Ok(temp)
    }

    fn verify_at(&self, path: &Path) -> Result<()> {
        self.output.verify()?;
        anyhow::ensure!(
            native::path_identity(path)? == native::identity(&self.held)?,
            "temporary ciphertext file changed"
        );
        Ok(())
    }

    pub(super) fn gpg_path(&self) -> Result<std::borrow::Cow<'_, Path>> {
        #[cfg(windows)]
        {
            // GnuPG rejects verbatim paths. Only change the tool argument, and
            // check that Win32 normalization still opens the staged file.
            let path = self.path().to_str().context("invalid GPG input path")?;
            let path =
                std::path::PathBuf::from(crate::path_display::strip_windows_verbatim_prefix(path));
            anyhow::ensure!(path.is_absolute(), "unsupported GPG input path");
            self.verify_at(&path)?;
            Ok(path.into())
        }
        #[cfg(not(windows))]
        Ok(self.path().into())
    }

    pub(super) fn path(&self) -> &Path {
        &self.output.resolved
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if self.verify_at(self.path()).is_ok() {
            let _ = std::fs::remove_file(self.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::process::Stdio;

    #[cfg(unix)]
    fn shell_child(script: &str, stdin: Stdio) -> tokio::process::Child {
        tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    #[track_caller]
    fn assert_child_reaped(pid: u32) {
        // Signal zero probes existence, including children still waiting to be reaped.
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn key_output_overflow_kills_and_reaps_without_waiting_for_exit() {
        for script in [
            "head -c 97 /dev/zero; exec sleep 30",
            "head -c 65537 /dev/zero >&2; exec sleep 30",
        ] {
            let child = shell_child(script, Stdio::inherit());
            let pid = child.id().unwrap();
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                read_key_output(child, false),
            )
            .await
            .expect("key output overflow must not wait for backend exit")
            .unwrap_err();
            assert_eq!(error.to_string(), "hybrid unwrap output exceeds limit");
            assert_child_reaped(pid);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn binary_encryption_drains_output_while_writing_large_input() {
        let child = shell_child("dd if=/dev/zero bs=16384 count=64 >&2; cat", Stdio::piped());
        let input: Vec<u8> = (0..1024 * 1024).map(|i| (i % 256) as u8).collect();
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            write_stdin_and_read_bytes(child, &input, 2 * 1024 * 1024),
        )
        .await
        .expect("binary encryption pipe deadlock")
        .unwrap();
        assert_eq!(*output, input);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn binary_encryption_output_limit_kills_and_reaps_child() {
        let child = shell_child("printf 12345; exec sleep 30", Stdio::piped());
        let pid = child.id().unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            write_stdin_and_read_bytes(child, b"", 4),
        )
        .await
        .expect("output overflow must not wait for backend exit");
        assert_eq!(
            result.unwrap_err().to_string(),
            "secret output exceeds size limit"
        );
        assert_child_reaped(pid);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn binary_encryption_input_failure_kills_and_reaps_child() {
        let child = shell_child("exec 0<&-; exec sleep 30", Stdio::piped());
        let pid = child.id().unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            write_stdin_and_read_bytes(child, &vec![b'x'; 1024 * 1024], 2 * 1024 * 1024),
        )
        .await
        .expect("stdin failure must not wait for backend exit");
        assert!(result.is_err());
        assert_child_reaped(pid);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn encryption_drains_both_pipes_while_writing_large_input() {
        let child = shell_child("dd if=/dev/zero bs=16384 count=64 >&2; cat", Stdio::piped());
        let input = vec![b'x'; 1024 * 1024];
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            write_stdin_and_wait(child, &input),
        )
        .await
        .expect("pipe deadlock")
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, input);
        assert!(output.stderr.starts_with(&vec![0; 1024 * 1024]));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn encryption_input_failure_kills_and_reaps_child() {
        let child = shell_child("exec 0<&-; exec sleep 30", Stdio::piped());
        let pid = child.id().unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            write_stdin_and_wait(child, &vec![b'x'; 1024 * 1024]),
        )
        .await
        .unwrap();
        assert!(result.is_err());
        assert_child_reaped(pid);
    }

    #[tokio::test]
    async fn mirror_decryption_does_not_clean_replacements_or_overwrite_occupied_names() {
        let root = crate::test_support::make_temp_dir("shine-ciphertext").await;
        let path = root.join("ciphertext");
        let target = OutputPath::new(&root, &path).unwrap();
        let file = TempFile::stage(target.clone(), "dGVzdA==").await.unwrap();
        assert!(TempFile::stage(target, "YQ==").await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"test");
        #[cfg(unix)]
        std::fs::remove_file(&path).unwrap();
        #[cfg(windows)]
        std::fs::rename(&path, root.join("saved")).unwrap();
        std::fs::write(&path, b"keep").unwrap();
        #[cfg(windows)]
        assert!(file.gpg_path().is_err());
        drop(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mirror_decryption_rechecks_before_creation_and_cleanup() {
        let root = crate::test_support::make_temp_dir("shine-temp-rebind").await;
        let path = root.join("input");
        let output = OutputPath::new(&root, &path).unwrap();
        let mirror = root.join("overlay");
        std::os::unix::fs::symlink(&root, &mirror).unwrap();
        assert!(TempFile::stage(output.clone(), "Zg==").await.is_err());
        assert!(!path.exists());
        std::fs::remove_file(&mirror).unwrap();
        let temp = TempFile::stage(output, "Zg==").await.unwrap();
        std::os::unix::fs::symlink(&root, &mirror).unwrap();
        drop(temp);
        assert_eq!(std::fs::read(&path).unwrap(), b"f");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn base64_standard_vectors_round_trip() {
        for (plain, encoded) in [
            (b"".as_slice(), ""),
            (b"f", "Zg=="),
            (b"ab", "YWI="),
            (b"foo", "Zm9v"),
            (b"\x00\xfb\xff", "APv/"),
        ] {
            assert_eq!(encode_base64_single_line(plain), encoded);
            let output = TempFile::plan(
                &std::env::temp_dir().join("test-state"),
                "shine-base64-test",
            )
            .unwrap();
            let file = TempFile::stage(output, encoded).await.unwrap();
            assert_eq!(tokio::fs::read(file.path()).await.unwrap(), plain);
        }
    }

    #[tokio::test]
    async fn base64_accepts_wrapped_ciphertext_and_preserves_binary_bytes() {
        let bytes: Vec<u8> = (0..=255).collect();
        let encoded = encode_base64_single_line(&bytes);
        assert!(!encoded.bytes().any(|byte| byte.is_ascii_whitespace()));
        let wrapped = encoded
            .as_bytes()
            .chunks(64)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join("\r\n");
        let output = TempFile::plan(
            &std::env::temp_dir().join("test-state"),
            "shine-base64-test",
        )
        .unwrap();
        let file = TempFile::stage(output, &format!(" \t{wrapped}\r\n"))
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(file.path()).await.unwrap(), bytes);
    }

    #[tokio::test]
    async fn base64_rejects_malformed_input_without_writing_or_echoing_it() {
        let output = TempFile::plan(
            &std::env::temp_dir().join("test-state"),
            "shine-base64-test",
        )
        .unwrap();
        let file = TempFile::stage(output.clone(), "dW5jaGFuZ2Vk")
            .await
            .unwrap();
        for invalid in [
            "Zg",
            "Zg=",
            "Zg===",
            "====",
            "A",
            "Zh==",
            "Zg==AAAA",
            "Zg==!",
            "-_8=",
            "Zg==\u{a0}",
        ] {
            let err = TempFile::stage(output.clone(), invalid)
                .await
                .err()
                .unwrap();
            assert_eq!(err.to_string(), "secret is not valid base64");
            assert!(!format!("{err:#}").contains(invalid));
            assert_eq!(tokio::fs::read(file.path()).await.unwrap(), b"unchanged");
        }
    }
}
