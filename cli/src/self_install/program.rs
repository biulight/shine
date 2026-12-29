//! Staged executable files belong to this operation only while their identity matches.
use crate::{env::workspace::file_groups::platform, persist::OutputPath};
use anyhow::{Result, ensure};
use std::{fs::File, path::Path};

pub(crate) struct StagedProgram {
    output: OutputPath,
    held: File,
}

impl StagedProgram {
    pub fn stage(
        destination: &OutputPath,
        prefix: &str,
        mut source: impl std::io::Read,
        mode: u32,
    ) -> Result<Self> {
        let name = format!(
            "{prefix}{}{}",
            uuid::Uuid::new_v4(),
            std::env::consts::EXE_SUFFIX
        );
        let output = destination.sibling(name.as_ref())?;
        let mut file = File::create_new(&output.resolved)?;
        // Keep a reader open through the version probe. A writer would
        // prevent execution on Unix, and an unpinned inode can be reused.
        let held = platform::open_read(&output.resolved)?;
        ensure!(
            platform::identity(&held)? == platform::identity(&file)?,
            "staged program changed; retry"
        );
        let staged = Self { output, held };
        std::io::copy(&mut source, &mut file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
        }
        #[cfg(windows)]
        let _ = mode;
        file.sync_all()?;
        drop(file);
        staged.verify()?;
        Ok(staged)
    }

    pub fn path(&self) -> &Path {
        &self.output.resolved
    }

    pub fn verify(&self) -> Result<()> {
        self.output.verify()?;
        ensure!(
            platform::path_identity(self.path())? == platform::identity(&self.held)?,
            "staged program changed; retry"
        );
        Ok(())
    }
}

impl Drop for StagedProgram {
    fn drop(&mut self) {
        if self.verify().is_ok() {
            let _ = std::fs::remove_file(self.path());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn mirror_program_cleanup_preserves_an_unlinked_and_recreated_stage() {
        let root = std::env::temp_dir().join(format!("shine-stage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let program = OutputPath::new(&root, &root.join("shine")).unwrap();
        let stage = StagedProgram::stage(&program, ".test-", b"test".as_slice(), 0o755).unwrap();
        let path = stage.path().to_owned();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"keep").unwrap();
        assert!(stage.verify().is_err());
        drop(stage);
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_dir_all(root).unwrap();
    }
}
