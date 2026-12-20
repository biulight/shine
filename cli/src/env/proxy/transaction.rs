//! One proxy command, including its rule, launcher group and installation receipt.
use super::{
    Config, EnvProxyRule, FileSnapshot, OutputPath, ProxyManifest, RuleEdit, RuntimeDirectory,
    capture_file, capture_files, capture_sync, escape_controls, launcher, manifest_path, rules,
    validate_install_command,
};
use crate::config::{ConfigTarget, ConfigWriteGuard};
use anyhow::{Context, Result, ensure};
use shine_core::runtime::{HeldLocks, RealHost};
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    Grant {
        rule: &'a EnvProxyRule,
        target: &'a Path,
    },
    #[cfg(test)]
    Install {
        with: &'a [String],
        target: &'a Path,
        rule_path: &'a Path,
    },
    Remove(Option<(bool, bool)>),
}

pub(super) struct Scope {
    runtime: RuntimeDirectory,
    lifecycle: OutputPath,
    target: ConfigTarget,
    held: HeldLocks,
}

#[derive(Clone)]
pub(super) struct LockedScope {
    runtime: RuntimeDirectory,
    lifecycle: OutputPath,
    pub(super) guard: ConfigWriteGuard,
}

impl LockedScope {
    pub(super) fn verify(&self) -> Result<()> {
        self.runtime.verify()?;
        self.lifecycle.verify()?;
        self.guard.verify()
    }
}

impl Scope {
    pub(super) fn new(
        config: &Config,
        rule_path: &Path,
        installation: Option<&RuntimeDirectory>,
    ) -> Result<Self> {
        let state = config.shine_dir();
        let runtime = match installation {
            Some(reviewed) => {
                reviewed.verify()?;
                reviewed.clone()
            }
            None => RuntimeDirectory::capture(state, Default::default())?,
        };
        Ok(Self {
            runtime,
            lifecycle: OutputPath::new(state, &state.join("proxy-lifecycle.lock"))?,
            target: config.config_target(rule_path)?,
            held: Default::default(),
        })
    }

    pub(super) fn verify(&self) -> Result<()> {
        self.runtime.verify()?;
        self.lifecycle.verify()?;
        self.target.verify()?;
        self.held.verify()
    }

    pub(super) async fn lock(&self) -> Result<LockedScope> {
        self.verify()?;
        let _lifecycle = self
            .held
            .acquire(&RealHost, &self.lifecycle.resolved)
            .await?;
        self.verify()?;
        // The publication guard pins both native handles, including on rollback.
        let guard = self.target.lock_tracked(&self.held).await?;
        self.verify()?;
        Ok(LockedScope {
            runtime: self.runtime.clone(),
            lifecycle: self.lifecycle.clone(),
            guard,
        })
    }
}

struct Change {
    path: OutputPath,
    before: Option<FileSnapshot>,
    after: Option<FileSnapshot>,
}

impl Change {
    fn write(&mut self, bytes: Vec<u8>, mode: Option<u32>) {
        self.after = Some(FileSnapshot {
            bytes,
            mode: if cfg!(unix) {
                mode.or_else(|| self.before.as_ref()?.mode).or(Some(0o644))
            } else {
                None
            },
        });
    }

    fn display(&self) -> String {
        escape_controls(&self.path.declared().display().to_string())
    }

    async fn check(&self, expected: &Option<FileSnapshot>) -> Result<()> {
        self.path.verify()?;
        ensure!(
            capture_file(self.path.declared()).await? == *expected,
            "proxy input changed at {}. Review the installation and retry",
            self.display()
        );
        Ok(())
    }

    async fn publish(&self, scope: &LockedScope, undo: bool) -> Result<()> {
        let (from, to) = if undo {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        scope.verify()?;
        self.path.verify()?;
        let Some(image) = to else {
            self.check(from).await?;
            scope.verify()?;
            self.path.verify()?;
            std::fs::remove_file(&self.path.resolved)?;
            return Ok(());
        };
        let path = self.path.clone();
        let scope = scope.clone();
        let expected = from.clone();
        let parent = path
            .resolved
            .parent()
            .context("missing proxy output parent")?;
        tokio::fs::create_dir_all(parent).await?;
        // Exclusive publication also protects a file recreated after a deletion.
        crate::persist::write_private_checked(
            &self.path.resolved,
            image.bytes.clone(),
            from.is_some(),
            image.mode,
            move |original| {
                scope.verify()?;
                if !undo && scope.guard.is_target(&path) {
                    scope.guard.verify_edit()?;
                }
                path.verify()?;
                ensure!(
                    capture_sync(original)? == expected,
                    "proxy file changed before publication"
                );
                Ok(())
            },
        )
        .await
    }

    async fn restore(&self, scope: &LockedScope) -> Result<()> {
        self.path.verify()?;
        if capture_file(self.path.declared()).await? == self.before {
            return Ok(());
        }
        self.publish(scope, true).await
    }
}

pub(super) async fn run(
    config: &Config,
    command: &str,
    windows: bool,
    operation: Operation<'_>,
    installation: Option<&RuntimeDirectory>,
    confirm: impl FnOnce(bool) -> Result<()>,
    hook: impl FnMut(&Path, bool) -> Result<()>,
) -> Result<()> {
    let state = config.shine_dir();
    let global = config.global_config_path();
    let (rule_path, review) = match operation {
        Operation::Grant { .. } => {
            validate_install_command(command, windows)?;
            (global.as_path(), None)
        }
        #[cfg(test)]
        Operation::Install { rule_path, .. } => {
            validate_install_command(command, windows)?;
            (rule_path, None)
        }
        Operation::Remove(review) => (global.as_path(), review),
    };
    let scope = Scope::new(config, rule_path, installation)?;
    let mut paths = launcher::paths(command, state, windows)?;
    paths.push(OutputPath::new(state, rule_path)?);
    paths.push(OutputPath::new(state, &manifest_path(state))?);
    let mut guards = if matches!(review, Some((true, _))) {
        None
    } else {
        Some(scope.lock().await?)
    };
    let (changes, recorded) = plan(config, command, windows, operation, paths).await?;
    if matches!(operation, Operation::Grant { .. }) {
        scope.verify()?;
        drop(guards);
        confirm(recorded)?;
        guards = Some(scope.lock().await?);
        config.verify_loaded_inputs("proxy authorization")?;
    } else if let Some((dry_run, yes)) = review {
        scope.verify()?;
        drop(guards);
        println!(
            "Remove proxy {} and its global rule in {}",
            escape_controls(command),
            escape_controls(&rule_path.display().to_string())
        );
        for change in &changes[..changes.len() - 1] {
            if change.path.declared() != rule_path && change.before.is_some() {
                println!("  {}", change.display());
            }
        }
        if dry_run {
            return Ok(());
        }
        confirm(yes)?;
        guards = Some(scope.lock().await?);
    }
    let locked = guards.as_ref().context("missing proxy locks")?;
    // Check the user rule before changing any member of its publication group.
    if changes
        .iter()
        .any(|c| locked.guard.is_target(&c.path) && c.before != c.after)
    {
        locked.guard.verify_edit()?;
    }
    apply(locked, &changes, hook).await?;
    drop(guards);
    if matches!(operation, Operation::Remove(_)) {
        println!("removed transparent proxy {command}");
    }
    Ok(())
}

async fn plan(
    config: &Config,
    command: &str,
    windows: bool,
    operation: Operation<'_>,
    paths: Vec<OutputPath>,
) -> Result<(Vec<Change>, bool)> {
    let state = config.shine_dir();
    let count = paths.len() - 2;
    let snapshots = capture_files(&paths).await?;
    let mut manifest = ProxyManifest::parse(snapshots[count + 1].as_ref()).with_context(|| {
        format!(
            "parsing {}",
            escape_controls(&manifest_path(state).display().to_string())
        )
    })?;
    let text = snapshots[count]
        .as_ref()
        .map(|snapshot| std::str::from_utf8(&snapshot.bytes))
        .transpose()?
        .unwrap_or_default();
    let edit = match operation {
        Operation::Grant { rule, .. } => {
            let input = config
                .config_inputs
                .iter()
                .find(|i| i.path == config.global_config_path())
                .context("missing proxy rule snapshot")?;
            ensure!(
                input.contents.as_ref().map(|s| s.as_bytes())
                    == snapshots[count].as_ref().map(|s| s.bytes.as_slice()),
                "proxy rule changed during authorization; review and retry"
            );
            ensure!(
                rule.command == command && rule.is_bound(),
                "invalid proxy grant"
            );
            RuleEdit::Install(rule.clone())
        }
        #[cfg(test)]
        Operation::Install { with, .. } => {
            RuleEdit::Install(EnvProxyRule::legacy(command, with.to_vec(), true))
        }
        Operation::Remove(_) => RuleEdit::Remove,
    };
    let installing = !matches!(operation, Operation::Remove(_));
    let new_global = installing
        && snapshots[count].is_none()
        && paths[count].declared() == super::absolute_path(config.global_config_path())?;
    let rendered = rules::render(text, command, edit, new_global, windows)?;
    let recorded = manifest.entry(command, windows)?;
    if matches!(operation, Operation::Remove(Some(_))) {
        recorded.context("proxy receipt changed; retry")?;
    }
    let migration = launcher::verify_edit(state, command, recorded, windows, &snapshots[..count])?;
    #[cfg(test)]
    let bound = matches!(recorded, Some(super::Receipt::Bound { .. }));
    let recorded = recorded.is_some();
    let rewrite_rule = rendered != text || installing;
    let mut changes: Vec<_> = paths
        .into_iter()
        .zip(snapshots)
        .map(|(path, before)| Change {
            path,
            before,
            after: None,
        })
        .collect();
    if rewrite_rule {
        changes[count].write(rendered.into_bytes(), Some(0o600));
    } else {
        changes[count].after = changes[count].before.clone();
    }
    let write_receipt = match operation {
        Operation::Grant { rule, target } => {
            let contents = launcher::grant_shims(state, command, windows)?;
            for (index, bytes) in contents.into_iter().enumerate() {
                changes[index].write(bytes, (index == 0).then_some(0o755));
            }
            let mut receipt = changes.pop().expect("manifest");
            let grant = super::Receipt::grant(state, rule, target, windows)?;
            manifest.entries.insert(command.into(), grant);
            // Invalidate the old authorization before publishing any new files.
            // Even 2.14.2 refuses a rule with mappings instead of with.
            changes.rotate_right(1);
            let final_bytes = toml::to_string_pretty(&manifest)?.into_bytes();
            if migration.is_some() {
                let Some(super::Receipt::Bound {
                    migration: prior, ..
                }) = manifest.entries.get_mut(command)
                else {
                    unreachable!()
                };
                *prior = migration;
                receipt.write(toml::to_string_pretty(&manifest)?.into_bytes(), None);
                let mut commit = Change {
                    path: receipt.path.clone(),
                    before: receipt.after.clone(),
                    after: None,
                };
                commit.write(final_bytes, None);
                changes.push(commit);
            } else {
                receipt.write(final_bytes, None);
            }
            changes.insert(1, receipt);
            return Ok((changes, recorded));
        }
        #[cfg(test)]
        Operation::Install { target, .. } => {
            ensure!(!bound, "cannot modify a bound proxy with the legacy writer");
            let contents = launcher::prepare_shims(command, target, state, windows)?;
            for (index, bytes) in contents.into_iter().enumerate() {
                changes[index].write(bytes, (index == 0).then_some(0o755));
            }
            manifest
                .entries
                .insert(command.into(), super::Receipt::Legacy(target.into()));
            true
        }
        // Keep the rule until the last launcher is gone, including an old
        // receipt paired with the first write of an interrupted migration.
        Operation::Remove(_) => manifest.entries.remove(command).is_some(),
    };
    let receipt = &mut changes[count + 1];
    if write_receipt {
        receipt.write(toml::to_string_pretty(&manifest)?.into_bytes(), None);
    } else {
        receipt.after = receipt.before.clone();
    }
    Ok((changes, recorded))
}

// During migration the receipt occurs twice. At a given boundary check the
// latest published image of each path, or its initial image if still untouched.
async fn check_images(changes: &[Change], done: usize) -> Result<()> {
    for (i, change) in changes.iter().enumerate() {
        let same = |c: &Change| c.path.declared() == change.path.declared();
        if i < done {
            if !changes[i + 1..done].iter().any(same) {
                change.check(&change.after).await?;
            }
        } else if !changes[..i].iter().any(same) {
            change.check(&change.before).await?;
        }
    }
    Ok(())
}

async fn apply(
    scope: &LockedScope,
    changes: &[Change],
    mut hook: impl FnMut(&Path, bool) -> Result<()>,
) -> Result<()> {
    // Recheck the exact review under both locks, including absent and unchanged files.
    check_images(changes, 0).await?;
    scope.verify()?;
    let mut touched = 0;
    let result = async {
        for (index, change) in changes.iter().enumerate() {
            if change.before == change.after {
                continue;
            }
            hook(change.path.declared(), false)?;
            check_images(changes, index).await?;
            let result = change.publish(scope, false).await.and_then(|()| {
                // A simulated sync failure must travel through the same error path
                // as a visible write, before this member enters the rollback set.
                hook(change.path.declared(), true).context(crate::persist::WritePublished)
            });
            // A failed precondition never owns a concurrent creation or removal.
            if result.is_ok()
                || result
                    .as_ref()
                    .is_err_and(|e| e.is::<crate::persist::WritePublished>())
            {
                touched = index + 1;
            }
            result?;
        }
        check_images(changes, changes.len()).await?;
        scope.verify()
    }
    .await;
    if let Err(error) = result {
        let mut failures = Vec::new();
        for change in changes[..touched].iter().rev() {
            if change.before != change.after
                && let Err(rollback) = change.restore(scope).await
            {
                failures.push(format!(
                    "{}: {}",
                    change.display(),
                    escape_controls(&format!("{rollback:#}"))
                ));
            }
        }
        if failures.is_empty() {
            return Err(error);
        }
        return Err(error.context(format!(
            "proxy rollback incomplete: {}",
            failures.join("; ")
        )));
    }
    Ok(())
}
