//! Local recovery of a managed checkout switch. Only the fixed mirror and
//! the two UUID-derived siblings may move. Keep displaced copies for review.
use super::*;
use crate::config::ConfigInput;
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use shine_core::{digest::sha256_hex, plan::SnapshotDigestV1, runtime::OVERLAY_STAGE_PREFIX};

const JOURNAL: &str = ".shine-overlay-clone-switch.json";
const CONFLICT: &str = "managed overlay switch evidence changed; preserve the checkout and reserved siblings for inspection";

pub(crate) fn check_pending(state: &Path) -> Result<()> {
    ensure!(
        !ConfigInput::is_present(&state.join(JOURNAL))?,
        "interrupted managed overlay switch; run 'shine preset pull' to recover before using the overlay"
    );
    Ok(())
}

type Identity = (u64, u64);

fn identity(dir: &Dir) -> Result<Identity> {
    let m = dir.dir_metadata()?;
    Ok((m.dev(), m.ino()))
}

fn observe(root: &Dir, name: &str) -> Result<Option<Identity>> {
    match root.open_dir_nofollow(name) {
        Ok(dir) => Ok(Some(identity(&dir)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context(CONFLICT),
    }
}

fn config_digest(input: &ConfigInput) -> Option<String> {
    input.contents.as_ref().map(|s| sha256_hex(s.as_bytes()))
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Switch {
    id: uuid::Uuid,
    parent: Identity,
    previous: Option<Identity>,
    incoming: Identity,
    before: Option<String>,
    desired: SnapshotDigestV1,
}

impl Switch {
    fn stage(&self) -> String {
        format!("{OVERLAY_STAGE_PREFIX}{}", self.id)
    }
    pub(super) fn backup(&self) -> String {
        format!("{OVERLAY_STAGE_PREFIX}previous-{}", self.id)
    }

    pub(super) async fn begin(
        config: &Config,
        root: &Dir,
        id: uuid::Uuid,
        previous: Option<&Dir>,
        stage: &Dir,
        desired: SnapshotDigestV1,
        guard: crate::config::ConfigWriteGuard,
    ) -> Result<Self> {
        let state = config.shine_dir();
        let path = config.global_config_path();
        let input = match config.config_inputs.iter().find(|input| input.path == path) {
            Some(reviewed) => reviewed.clone(),
            None => ConfigInput::capture(&path).await?,
        };
        let switch = Self {
            id,
            parent: identity(root)?,
            previous: previous.map(identity).transpose()?,
            incoming: identity(stage)?,
            before: config_digest(&input),
            desired,
        };
        #[cfg(test)]
        super::tests::pause_switch(state, "digest");
        ensure!(
            observe(root, &switch.backup())?.is_none()
                && observe(root, "overlay")? == switch.previous
                && observe(root, &switch.stage())? == Some(switch.incoming),
            CONFLICT
        );
        crate::persist::write_checked(
            &state.join(JOURNAL),
            serde_json::to_vec(&switch)?,
            false,
            true,
            move || {
                guard.verify()?;
                input.verify_sync()
            },
        )
        .await?;
        Ok(switch)
    }

    fn verify(&self, state: &Path) -> Result<()> {
        let current = Dir::open_ambient_dir(state, cap_std::ambient_authority())?;
        ensure!(
            identity(&current)? == self.parent
                && ConfigInput::capture_sync(&state.join(JOURNAL))?
                    .contents
                    .as_deref()
                    == Some(serde_json::to_string(self)?.as_str()),
            CONFLICT
        );
        Ok(())
    }

    pub(crate) fn check_save(&self, state: &Path) -> Result<()> {
        let root = Dir::open_ambient_dir(state, cap_std::ambient_authority())?;
        self.verify_published(state, &root)
    }

    fn verify_published(&self, state: &Path, root: &Dir) -> Result<()> {
        ensure!(
            observe(root, "overlay")? == Some(self.incoming)
                && observe(root, &self.backup())? == self.previous
                && observe(root, &self.stage())?.is_none(),
            CONFLICT
        );
        self.verify(state)
    }

    pub(super) fn finish_published(
        &self,
        state: &Path,
        root: &Dir,
        verify_owner: impl Fn() -> Result<()>,
    ) -> Result<()> {
        self.verify_published(state, root)?;
        Self::retire(state, verify_owner)
    }

    fn finish(&self, state: &Path, verify_owner: impl Fn() -> Result<()>) -> Result<()> {
        self.verify(state)?;
        Self::retire(state, verify_owner)
    }

    fn retire(state: &Path, verify_owner: impl Fn() -> Result<()>) -> Result<()> {
        verify_owner()?;
        std::fs::remove_file(state.join(JOURNAL)).context("retiring managed overlay switch")
    }

    // Every intermediate state is safe to retry, including another interruption
    // between parking the new checkout and restoring the previous one.
    pub(super) async fn restore(
        &self,
        state: &Path,
        root: &Dir,
        verify_owner: impl Fn() -> Result<()>,
    ) -> Result<()> {
        verify_owner()?;
        self.verify(state)?;
        let input = ConfigInput::capture(&state.join("config.toml")).await?;
        ensure!(self.before == config_digest(&input), CONFLICT);
        let live = observe(root, "overlay")?;
        let staged = observe(root, &self.stage())?;
        let retired = observe(root, &self.backup())?;
        if live == self.previous && retired.is_none() && staged == Some(self.incoming) {
            return self.finish(state, verify_owner);
        }
        ensure!(retired == self.previous, CONFLICT);
        if live == Some(self.incoming) && staged.is_none() {
            verify_owner()?;
            publish_clone(root, "overlay", self.stage().as_ref())?;
            #[cfg(test)]
            super::tests::pause_switch(state, "parked");
        } else {
            ensure!(live.is_none() && staged == Some(self.incoming), CONFLICT);
        }
        if self.previous.is_some() {
            ensure!(observe(root, &self.backup())? == self.previous, CONFLICT);
            verify_owner()?;
            publish_clone(root, &self.backup(), "overlay".as_ref())?;
            #[cfg(test)]
            super::tests::pause_switch(state, "restored");
        }
        ensure!(
            observe(root, "overlay")? == self.previous
                && observe(root, &self.stage())? == Some(self.incoming),
            CONFLICT
        );
        self.finish(state, verify_owner)
    }
}

pub(crate) async fn recover(config: &Config) -> Result<bool> {
    let state = config.shine_dir();
    let journal = state.join(JOURNAL);
    if !ConfigInput::is_present(&journal)? {
        return Ok(false);
    }
    let operation = crate::persist::RegistryWrite::acquire(state, "app-lifecycle.lock").await?;
    let target = config.config_target(&config.global_config_path())?;
    let Some(text) = ConfigInput::capture(&journal).await?.contents else {
        bail!("overlay switch already completed; retry the command");
    };
    let switch: Switch = serde_json::from_str(&text).context(CONFLICT)?;
    switch.verify(state)?;
    let input = config
        .config_inputs
        .iter()
        .find(|input| input.path == config.global_config_path())
        .context(CONFLICT)?;
    input.verify().await?;
    let root = Dir::open_ambient_dir(state, cap_std::ambient_authority())?;
    let published = if let Some((url, branch, dir)) = config.active_overlay_git_source()
        && binding::selector(url, branch)? == switch.desired
        && observe(&root, "overlay")? == Some(switch.incoming)
    {
        // The App lock protects this checkout. Git can wait on other processes,
        // so bind its decision to local evidence before taking the config lock.
        let evidence = local_source_evidence(dir)?;
        verified_source(url, branch, dir).await?;
        ensure!(local_source_evidence(dir)? == evidence, CONFLICT);
        #[cfg(test)]
        if std::env::var("SHINE_TEST_SWITCH_PHASE").as_deref() == Ok("changed-head") {
            let probe = std::fs::File::options()
                .write(true)
                .open(state.join("config-write.lock"))
                .unwrap();
            probe
                .try_lock()
                .expect("configuration lock held during Git verification");
            std::fs::write(dir.join(".git/HEAD"), format!("{}\n", "0".repeat(40)))?;
        }
        Some((dir, evidence))
    } else {
        None
    };
    let guard = target.lock_tracked(&operation.held).await?;
    switch.verify(state)?;
    input.verify_sync()?;
    if let Some((dir, evidence)) = published {
        ensure!(local_source_evidence(dir)? == evidence, CONFLICT);
        guard.verify()?;
        switch.finish_published(state, &root, || guard.verify())?;
        println!(
            "Verified the published managed overlay. Review development trust for affected targets."
        );
        if switch.previous.is_some() {
            println!(
                "Previous overlay preserved at {}",
                escape_controls(&state.join(switch.backup()).display().to_string())
            );
        }
    } else {
        binding::check_consumers(&state.join("overlay")).await?;
        guard.verify()?;
        input.verify_sync()?;
        switch.restore(state, &root, || guard.verify()).await?;
        println!(
            "Restored the previous overlay selection. Unused clone preserved at {}",
            escape_controls(&state.join(switch.stage()).display().to_string())
        );
    }
    println!("No sources were pulled. Run 'shine preset pull' again to synchronize.");
    Ok(true)
}
