//! Bind approval to the files behind the resolved settings, including absent inputs.
use crate::config::{Config, ConfigInput, EnvLayerKind};
use anyhow::{Result, ensure};
use shine_core::{digest::sha256_hex, plan::SnapshotDigestV1, runtime::ConfigurationCheck};
use std::{future::Future, path::PathBuf, pin::Pin};

pub(super) struct VerifiedConfig {
    // The CLI continues to display just the active config file's version.
    pub display: String,
    pub revision: String,
    pub inputs: Inputs,
}

// Retain only paths and digests across lock waits, never another copy of Env values.
pub(super) struct Inputs {
    files: Vec<(PathBuf, String)>,
    managed_overlay: Option<(PathBuf, bool)>,
}

fn file_version(input: &ConfigInput) -> String {
    match &input.contents {
        Some(text) => format!("present:{}", sha256_hex(text.as_bytes())),
        None => "missing".to_owned(),
    }
}

impl ConfigurationCheck for Inputs {
    fn verify(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            // A managed checkout can appear for the first time without an Env file.
            if let Some((path, expected)) = &self.managed_overlay {
                if let Some(state) = path.parent() {
                    crate::git_pull::recovery::check_pending(state)?;
                }
                let present = Config::managed_overlay_present(path)?;
                ensure!(
                    present == *expected,
                    "configuration changed during overlay selection; retry the command"
                );
            }
            for (path, expected) in &self.files {
                ensure!(
                    file_version(&ConfigInput::capture(path).await?) == *expected,
                    "configuration changed at {}; retry the command",
                    crate::output::escape_controls(&path.display().to_string())
                );
            }
            Ok(())
        })
    }
}

pub(super) async fn verified_config(config: &Config) -> Result<VerifiedConfig> {
    let mut files = config
        .config_inputs
        .iter()
        .map(|input| (input.path.clone(), file_version(input)))
        .collect::<Vec<_>>();
    let active = config.config_path();
    if !files.iter().any(|(path, _)| path == active) {
        // Programmatically constructed configs can omit the active file.
        files.push((
            active.to_owned(),
            file_version(&ConfigInput::capture(active).await?),
        ));
    }
    let managed_overlay = config
        .active_overlay_git_source()
        .filter(|_| !config.env_layers.is_empty())
        .map(|(_, _, dir)| {
            (
                dir.to_owned(),
                config
                    .env_layers
                    .iter()
                    .any(|l| l.kind == EnvLayerKind::Overlay),
            )
        });
    if let Some((dir, true)) = &managed_overlay
        && Config::managed_overlay_present(&dir.join(".git"))?
    {
        // A relink or sync can reuse both the directory and identical Env bytes.
        // The local Git config holds origin and the verified selector/commit.
        let path = dir.join(".git/config");
        let version = file_version(&ConfigInput::capture(&path).await?);
        files.push((path, version));
    }
    let inputs = Inputs {
        files,
        managed_overlay,
    };
    inputs.verify().await?;

    let mut revision = SnapshotDigestV1::builder("shine-cli-config-v1");
    revision.add_observation("active", active.as_os_str().as_encoded_bytes())?;
    let mut display = String::new();
    for (index, (path, version)) in inputs.files.iter().enumerate() {
        revision.add_observation(format!("path:{index}"), path.as_os_str().as_encoded_bytes())?;
        revision.add_observation(format!("file:{index}"), version)?;
        if path == active {
            display.clone_from(version);
        }
    }
    Ok(VerifiedConfig {
        display,
        revision: revision.finish().as_hex(),
        inputs,
    })
}

#[cfg(test)]
#[tokio::test]
async fn managed_overlay_pending_switch_invalidates_a_waiting_plan() {
    let state = crate::test_support::make_temp_dir("waiting-plan").await;
    let inputs = Inputs {
        files: vec![],
        managed_overlay: Some((state.join("overlay"), false)),
    };
    inputs.verify().await.unwrap();
    // A killed switch can leave the mirror absent, just as it was at review.
    std::fs::write(state.join(".shine-overlay-clone-switch.json"), b"{}").unwrap();
    assert!(
        inputs
            .verify()
            .await
            .unwrap_err()
            .to_string()
            .contains("shine preset pull")
    );
    std::fs::remove_dir_all(state).unwrap();
}
