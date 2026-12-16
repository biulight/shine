use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Write a `shine.toml` preset-metadata template into `dir`, refusing to
/// overwrite an existing file unless `force` is set.
///
/// Returns the written path and whether an existing file was overwritten.
pub fn write_shine_toml_template(
    dir: &Path,
    force: bool,
    template: &str,
) -> Result<(PathBuf, bool)> {
    write_checked_template(dir, force, template, || Ok(()))
}

pub fn write_checked_template(
    dir: &Path,
    force: bool,
    template: &str,
    verify: impl Fn() -> Result<()>,
) -> Result<(PathBuf, bool)> {
    let path = dir.join("shine.toml");
    const EXISTS: &str = "shine.toml already exists; use --force to overwrite";
    let context = || format!("writing {}", path.display());
    let previous = match std::fs::symlink_metadata(&path) {
        Ok(_) if !force => bail!(EXISTS),
        Ok(metadata) if metadata.is_file() || metadata.is_symlink() => Some(metadata),
        Ok(_) => bail!("{} must be a regular file", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(context),
    };
    let overwritten = previous.is_some();
    // Force replaces the directory entry. Only a regular file supplies permissions.
    let permissions = previous
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.permissions());
    let temp = dir.join(format!(".shine-write-{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(mode) = &permissions {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(mode.mode());
    }
    verify()?;
    let mut file = options.open(&temp).with_context(context)?;
    let staged = (|| {
        file.write_all(template.as_bytes())?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()
    })();
    drop(file);
    verify()?;
    if let Err(error) =
        staged.and_then(|()| crate::persist::replace_synced_blocking(&temp, &path, force))
    {
        let _ = std::fs::remove_file(&temp);
        if !force && error.kind() == std::io::ErrorKind::AlreadyExists {
            bail!(EXISTS);
        }
        return Err(error).with_context(context);
    }
    Ok((path, overwritten))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALREADY_EXISTS: &str = "shine.toml already exists; use --force to overwrite";

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("shine-template-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn template_creation_preserves_dangling_symlink_and_absent_referent() {
        let directory = Directory::new();
        let path = directory.0.join("shine.toml");
        let referent = directory.0.join("unrelated.toml");
        std::os::unix::fs::symlink(&referent, &path).unwrap();

        let error = write_shine_toml_template(&directory.0, false, "template").unwrap_err();

        assert_eq!(error.to_string(), ALREADY_EXISTS);
        assert_eq!(std::fs::read_link(&path).unwrap(), referent);
        assert!(!referent.exists());
    }

    #[test]
    fn concurrent_template_creation_preserves_the_only_winner() {
        const WRITERS: usize = 8;
        let directory = Directory::new();
        let barrier = std::sync::Barrier::new(WRITERS);
        let path = directory.0.join("shine.toml");
        let mut winners = Vec::new();
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for index in 0..WRITERS {
                let root = &directory.0;
                let barrier = &barrier;
                handles.push(scope.spawn(move || {
                    let template = format!("writer = {index}\n").repeat(1024);
                    barrier.wait();
                    let result = write_shine_toml_template(root, false, &template);
                    (template, result)
                }));
            }
            for handle in handles {
                let (template, result) = handle.join().unwrap();
                match result {
                    Ok((written, overwritten)) => {
                        assert_eq!(written, path);
                        assert!(!overwritten);
                        winners.push(template);
                    }
                    Err(error) => assert_eq!(error.to_string(), ALREADY_EXISTS),
                }
            }
        });
        assert_eq!(winners.len(), 1);
        assert_eq!(std::fs::read_to_string(path).unwrap(), winners[0]);
    }
}
