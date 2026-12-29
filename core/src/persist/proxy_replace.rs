//! Recover partial ReplaceFileW failures without replacing a new owner.
use super::WritePublished;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub(super) type Replace = fn(&Path, &Path, &Path) -> Result<()>;

#[derive(Debug)]
pub(super) struct RecoveryNeeded {
    original: PathBuf,
    backup: PathBuf,
    staged: PathBuf,
}

impl std::fmt::Display for RecoveryNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "file replacement recovery incomplete for {:?}. Preserve remaining recovery files {:?} and {:?}",
            self.original, self.backup, self.staged
        )
    }
}

pub(super) fn publish(
    path: &Path,
    temp: &Path,
    replace: Replace,
    verify: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    use cap_fs_ext::MetadataExt;
    use std::fs;

    // ReplaceFileW leaves the original in place on 1176 only when given a
    // backup name. On 1177 the original is at that name, including its streams.
    let backup = path.with_file_name(format!(".shine-backup-{}", uuid::Uuid::new_v4()));
    let recovery = || RecoveryNeeded {
        original: path.to_owned(),
        backup: backup.clone(),
        staged: temp.to_owned(),
    };
    let identify = |candidate: &Path| -> Result<_> {
        verify(candidate)?;
        let file = cap_std::fs::File::from_std(fs::File::open(candidate)?);
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1,
            "replacement requires a regular file with exactly one hard link"
        );
        Ok((meta.dev(), meta.ino()))
    };
    let original = identify(path)?;
    let check_original = |candidate: &Path| -> Result<()> {
        ensure!(
            identify(candidate)? == original,
            "original file changed during replacement"
        );
        Ok(())
    };
    match replace(path, temp, &backup) {
        Ok(()) => check_original(&backup)
            .and_then(|()| Ok(fs::remove_file(&backup)?))
            .context(WritePublished)
            .with_context(recovery),
        Err(error) => {
            let partial = error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.raw_os_error() == Some(1177));
            let restore = || -> Result<()> {
                if partial {
                    check_original(&backup)?;
                    // Never overwrite a concurrent creation at the original path.
                    super::replace_synced_blocking(&backup, path, false)?;
                }
                check_original(path)
            };
            if let Err(failure) = restore() {
                return Err(error.context(failure).context(recovery()));
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::{PublicationMode, checked_publication};
    use std::fs;

    const ORIGINAL: &[u8] = b"unrelated = true\n[[env_proxy]]\ncommand = 'demo'\n";

    // Use real filesystem moves for the documented ReplaceFileW failure states.
    fn simulate(path: &Path, temp: &Path, backup: &Path) -> Result<()> {
        let name = path.file_name().unwrap().to_str().unwrap();
        let code = match name {
            "ordinary" => 5,
            "unchanged" => 1176,
            "partial" | "conflict" => {
                fs::rename(path, backup)?;
                if name == "conflict" {
                    fs::write(path, b"new owner")?;
                }
                1177
            }
            "success" => {
                fs::rename(path, backup)?;
                fs::rename(temp, path)?;
                return Ok(());
            }
            _ => unreachable!(),
        };
        Err(std::io::Error::from_raw_os_error(code).into())
    }

    #[test]
    fn f16_replacement_rejects_a_new_hard_link_without_assuming_a_proxy() {
        let dir = std::env::temp_dir().join(format!("shine-links-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        let temp = dir.join("staged");
        fs::write(&path, ORIGINAL).unwrap();
        fs::write(&temp, b"updated").unwrap();
        fs::hard_link(&path, dir.join("alias")).unwrap();
        let error = publish(&path, &temp, simulate, |_| Ok(())).unwrap_err();
        assert_eq!(fs::read(path).unwrap(), ORIGINAL);
        let message = error.to_string();
        assert!(
            message.contains("hard link") && !message.contains("proxy"),
            "{error:#}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_replace_keeps_changed_backup_and_marks_publication_for_rollback() {
        let dir = std::env::temp_dir().join(format!("shine-backup-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, ORIGINAL).unwrap();
        let error = checked_publication(
            &path,
            b"published".to_vec(),
            true,
            PublicationMode::PreserveSecurity(|path, temp, backup| {
                fs::rename(path, backup)?;
                fs::rename(temp, path)?;
                fs::write(backup, b"concurrent change")?;
                Ok(())
            }),
            |original| {
                ensure!(fs::read(original)? == ORIGINAL, "backup changed");
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(error.is::<WritePublished>(), "{error:#}");
        let recovery = error
            .downcast_ref::<RecoveryNeeded>()
            .expect("missing recovery paths");
        assert_eq!(recovery.original, path);
        assert_eq!(fs::read(&path).unwrap(), b"published");
        assert_eq!(fs::read(&recovery.backup).unwrap(), b"concurrent change");
        assert!(
            error
                .to_string()
                .contains(&format!("{:?}", recovery.backup))
        );
        assert!(!recovery.staged.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_replace_restores_original_or_retains_evidence_on_conflict() {
        for case in ["ordinary", "unchanged", "partial", "conflict", "success"] {
            let dir = std::env::temp_dir().join(format!("shine-replace-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            let path = dir.join(case);
            fs::write(&path, ORIGINAL).unwrap();
            #[cfg(windows)]
            let acl = {
                fs::write(dir.join(format!("{case}:personal")), b"named stream").unwrap();
                crate::persist::windows_profile::tests::protect_profile(&path)
            };
            let result = checked_publication(
                &path,
                b"updated".to_vec(),
                true,
                PublicationMode::PreserveSecurity(simulate),
                |original| {
                    ensure!(fs::read(original)? == ORIGINAL, "wrong original");
                    Ok(())
                },
            )
            .await;
            let files: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            if case == "success" {
                result.unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"updated");
                assert_eq!(files.len(), 1);
            } else {
                let error = result.unwrap_err();
                assert!(!error.is::<WritePublished>());
                let original = if case == "conflict" {
                    assert_eq!(fs::read(&path).unwrap(), b"new owner");
                    assert!(error.is::<RecoveryNeeded>(), "{error:#}");
                    assert_eq!(files.len(), 3);
                    for file in &files {
                        if file != &path {
                            assert!(
                                error
                                    .to_string()
                                    .contains(&*file.file_name().unwrap().to_string_lossy())
                            );
                        }
                    }
                    files
                        .iter()
                        .find(|p| {
                            p.file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with(".shine-backup-")
                        })
                        .unwrap()
                } else {
                    assert_eq!(files.len(), 1);
                    &path
                };
                assert_eq!(fs::read(original).unwrap(), ORIGINAL, "{case}");
                #[cfg(windows)]
                {
                    assert_eq!(
                        crate::persist::windows_profile::tests::acl_script(
                            original,
                            "(Get-Acl -LiteralPath $env:SHINE_ACL_TEST_PATH).Sddl"
                        ),
                        acl
                    );
                    let mut stream = original.as_os_str().to_owned();
                    stream.push(":personal");
                    assert_eq!(fs::read(stream).unwrap(), b"named stream");
                }
            }
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
