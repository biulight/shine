//! Credential preparation for the bound protocol. No legacy launcher can call this.
use super::{Association, Config, Effective, EnvProxyRule, ProxyManifest, View, authorization};
use crate::{
    config::{EnvLayer, EnvLayerKind, ProxyMapping, ProxySource},
    env::{
        EnvVarSpec, StoredValue, secret_key,
        workspace::{self, SensitiveValues},
    },
    secret::{self, BackendKind},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, path::PathBuf};

#[cfg(not(unix))]
use crate::proc::ensure_command as ensure_backend;

// A later backend must be executable before the batch releases its first
// value. Like PATH lookup, keep looking past a file without execute access.
#[cfg(unix)]
fn ensure_backend(name: &str) -> Result<()> {
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let path = directory.join(name);
            if path
                .metadata()
                .is_ok_and(|metadata| super::executable(&path, &metadata))
            {
                return Ok(());
            }
        }
    }
    anyhow::bail!("no executable {name} found on PATH")
}

pub(super) struct Prepared {
    config: Config,
    values: SensitiveValues,
    user_overlay: Option<bool>,
    managed_binding: Option<shine_core::plan::SnapshotDigestV1>,
    identities: Option<Vec<PathBuf>>,
}

impl Prepared {
    pub(super) fn without_injection(config: Config) -> Self {
        Self {
            config,
            values: SensitiveValues::default(),
            user_overlay: None,
            managed_binding: None,
            identities: None,
        }
    }

    // The launcher must repeat this under both locks alongside its own receipt,
    // runtime, launcher and target checks. Never reread values to fill a gap.
    pub(super) fn verified_values(&self) -> Result<&SensitiveValues> {
        self.config.verify_loaded_inputs("proxy preparation")?;
        if let Some(present) = self.user_overlay {
            ensure!(
                self.config.checked_presets_overlay_dir()?.is_some() == present
                    && self.config.managed_env_binding()? == self.managed_binding,
                "proxy overlay changed; retry the command"
            );
        }
        if let Some(paths) = &self.identities {
            ensure!(
                *paths == self.config.resolved_age_identities()
                    && paths.iter().all(|p| p.is_file()),
                "proxy age identities changed; retry the command"
            );
        }
        Ok(&self.values)
    }
}

type Selection<'a> = Vec<(String, StoredValue<'a>)>;

/// None means no logical key was present. A partial match is terminal even
/// when the other scope could provide the entire rule.
fn select<'a>(
    scope: &str,
    layers: &'a [EnvLayer],
    specs: &[EnvVarSpec],
) -> Result<Option<Selection<'a>>> {
    let lookup = |key: &str| {
        layers
            .iter()
            .rev()
            .find_map(|layer| layer.values.get(key).map(String::as_str))
    };
    let mut selected = Vec::new();
    let mut missing = BTreeSet::new();
    for spec in specs {
        let key = secret_key(&spec.source);
        let stored = if let Some(value) = lookup(&key) {
            StoredValue::Secret { key, value }
        } else if let Some(value) = lookup(&spec.source) {
            ensure!(!value.contains('\0'), "proxy value contains NUL");
            StoredValue::Plaintext(value)
        } else {
            missing.insert(spec.source.as_str());
            continue;
        };
        selected.push((spec.target.clone(), stored));
    }
    ensure!(
        selected.is_empty() || missing.is_empty(),
        "incomplete proxy values in {scope} scope. Missing: {}. Provide all keys in one scope.",
        missing.into_iter().collect::<Vec<_>>().join(", ")
    );
    Ok((!selected.is_empty()).then_some(selected))
}

/// Perform local checks for the entire batch before even probing a backend.
async fn preflight(
    config: &mut Config,
    selected: &[(String, StoredValue<'_>)],
) -> Result<Option<Vec<PathBuf>>> {
    let mut checked = BTreeSet::new();
    let mut gpg = false;
    let mut age = false;
    let mut hybrid = false;
    for (_, stored) in selected {
        let StoredValue::Secret { key, value } = stored else {
            continue;
        };
        if !checked.insert(key) {
            continue;
        }
        match secret::validate_value_ciphertext(value)? {
            BackendKind::Gpg => gpg = true,
            BackendKind::Age => age = true,
            BackendKind::Hybrid => hybrid = true,
        }
    }
    if gpg {
        ensure_backend("gpg")?;
    }
    if !age && !hybrid {
        return Ok(None);
    }
    ensure!(
        !config.identity_review_required(),
        "automatic proxy cannot confirm age identities. Use absolute user paths and remove obsolete project identity settings"
    );
    let identities = config.decryption_identities()?;
    if age {
        ensure_backend("age")?;
        secret::check_identity_files(&identities).await?;
    }
    if hybrid {
        let selection = secret::hybrid::Selection::Unattended {
            gpg_available: || ensure_backend("gpg").is_ok(),
        };
        let choice = secret::hybrid::select_batch(config, selection).await?;
        ensure_backend(secret::hybrid::backend_name(choice))?;
        gpg |= choice == BackendKind::Gpg;
        if choice == BackendKind::Age && !age {
            secret::check_identity_files(&identities).await?;
            age = true;
        }
    }
    // In an age-only batch its own version probe already precedes every
    // decrypt. In a mixed batch GPG could otherwise release a value first.
    if age && gpg {
        secret::preflight_age_decryption(config.shine_dir()).await?;
    }
    Ok(age.then_some(identities))
}

/// The launcher has already checked the grant under both locks and discovered
/// the project outside them. Recheck the user association in that project view.
pub(super) async fn prepare(
    config: Config,
    manifest: &ProxyManifest,
    command: &str,
    windows: bool,
) -> Result<Prepared> {
    ensure!(
        matches!(
            manifest.association(&config, command, windows)?,
            Association::Bound(_)
        ),
        "proxy requires a bound authorization"
    );
    let mut prepared = Prepared::without_injection(config);
    let config = &mut prepared.config;
    let effective = View::read(config, windows)?.before_source_selection(command)?;
    if effective == Effective::Disabled {
        prepared.verified_values()?;
        return Ok(prepared);
    }
    crate::proc::with_proxy_tools(command, prepare_enabled(prepared, command, windows)).await
}

async fn prepare_enabled(mut prepared: Prepared, command: &str, windows: bool) -> Result<Prepared> {
    let config = &mut prepared.config;
    let rule = EnvProxyRule::unique_for_platform(&config.env_proxy, command, windows)?
        .context("missing proxy grant")?;
    let ProxyMapping::Bound {
        mappings, source, ..
    } = &rule.mapping
    else {
        anyhow::bail!("missing proxy grant");
    };
    let specs = authorization::parse_mappings(mappings, windows)?;
    let (project, mut inputs) = if config.is_project_config() {
        config.capture_project_env(config.config_path()).await?
    } else {
        Default::default()
    };
    let user;
    let keys = || {
        specs
            .iter()
            .map(|s| s.source.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let selected = if let Some(selected) = select("project", &project, &specs)? {
        selected
    } else {
        ensure!(
            !config.legacy_project.overlay,
            "legacy project overlay may change the credential source; provide all required project values before migration"
        );
        ensure!(
            *source == ProxySource::Inherit,
            "proxy requires all values in the project. Missing: {}",
            keys()
        );
        let user_inputs;
        // Bracket the resolver's Git verification with the same evidence
        // that can later be checked synchronously under the launch locks.
        prepared.managed_binding = config.managed_env_binding()?;
        (user, user_inputs) = config.capture_user_env().await?;
        prepared.user_overlay = Some(user.iter().any(|layer| layer.kind == EnvLayerKind::Overlay));
        inputs.extend(user_inputs);
        select("user", &user, &specs)?
            .with_context(|| format!("missing user proxy values: {}", keys()))?
    };
    // Main configuration files were already observed during grant and project lookup.
    for input in inputs {
        if !config.config_inputs.contains(&input) {
            config.config_inputs.push(input);
        }
    }
    prepared.verified_values()?;
    prepared.identities = preflight(&mut prepared.config, &selected).await?;
    prepared.verified_values()?;
    prepared.values = workspace::materialize_explicit_values(&prepared.config, selected).await?;
    ensure!(
        prepared.values.values().all(|v| !v.contains('\0')),
        "proxy value contains NUL"
    );
    // HEAD may have moved during decryption without a local config edit.
    // Leave Git interpretation to Git while both locks are still released.
    if prepared.managed_binding.is_some()
        && let Some((url, branch, dir)) = prepared.config.active_overlay_git_source()
    {
        crate::git_pull::verified_source(url, branch, dir).await?;
    }
    prepared.verified_values()?;
    Ok(prepared)
}

#[cfg(test)]
mod tests;
