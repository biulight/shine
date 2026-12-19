//! Check the user grant and receipt as one authorization. Project rules and
//! switches may restrict an authorization but cannot establish one.
use super::{
    Config, EnvProxyRule, ProxyManifest, absolute_path, launcher, validate_install_command,
};
use crate::config::{ProxyMapping, ProxySource};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Receipt {
    Legacy(PathBuf),
    Bound {
        format: String,
        target: PathBuf,
        binding: String,
        migration: Option<launcher::Migration>,
    },
}

pub(super) enum Association<'a> {
    Legacy(Option<&'a Path>),
    Bound(&'a Path),
}

const REBIND: &str = "proxy authorization is missing or inconsistent. Restore a matching installation or explicitly rebind the proxy";
const FORMAT: &str = "bound-v1";

impl ProxyManifest {
    pub(super) fn entry(&self, command: &str, windows: bool) -> Result<Option<&Receipt>> {
        if windows {
            launcher::check_names(command, self.entries.keys())?;
        }
        let entry = self.entries.get(command);
        if let Some(Receipt::Legacy(path)) = entry {
            ensure!(path.is_absolute(), "proxy manifest target must be absolute");
        }
        if let Some(Receipt::Bound { format, target, .. }) = entry {
            ensure!(format == FORMAT && target.is_absolute(), "{REBIND}");
        }
        Ok(entry)
    }

    #[cfg(test)]
    pub(super) fn legacy_target(&self, command: &str, windows: bool) -> Result<Option<&Path>> {
        match self.entry(command, windows)? {
            None => Ok(None),
            Some(Receipt::Legacy(path)) => Ok(Some(path)),
            Some(Receipt::Bound { .. }) => {
                bail!("cannot modify a bound proxy with the legacy writer")
            }
        }
    }

    pub(super) fn association(
        &self,
        config: &Config,
        command: &str,
        windows: bool,
    ) -> Result<Association<'_>> {
        let rule = EnvProxyRule::unique_for_platform(&config.env_proxy, command, windows)?;
        ensure!(rule.is_none_or(|r| r.command == command), "{REBIND}");
        match (self.entry(command, windows)?, rule.map(|r| &r.mapping)) {
            (
                Some(Receipt::Bound {
                    format,
                    target,
                    binding,
                    migration: None,
                }),
                Some(ProxyMapping::Bound {
                    grant_id,
                    mappings,
                    source,
                }),
            ) => {
                validate_install_command(command, windows)?;
                ensure!(format == FORMAT && target.is_absolute(), "{REBIND}");
                let root = absolute_path(config.shine_dir().to_owned())?;
                let expected = proof(&root, command, target, grant_id, mappings, *source, windows)?;
                ensure!(binding == &expected, "{REBIND}");
                Ok(Association::Bound(target))
            }
            (Some(Receipt::Bound { .. }), _) | (_, Some(ProxyMapping::Bound { .. })) => {
                bail!("{REBIND}")
            }
            (Some(Receipt::Legacy(path)), _) => Ok(Association::Legacy(Some(path))),
            (None, _) => Ok(Association::Legacy(None)),
        }
    }
}

impl Receipt {
    pub(super) fn grant(
        root: &Path,
        rule: &EnvProxyRule,
        target: &Path,
        windows: bool,
    ) -> Result<Self> {
        let ProxyMapping::Bound {
            grant_id,
            mappings,
            source,
        } = &rule.mapping
        else {
            bail!("missing proxy grant");
        };
        ensure!(target.is_absolute() && root.is_absolute(), "{REBIND}");
        Ok(Self::Bound {
            format: FORMAT.into(),
            target: target.into(),
            binding: proof(
                root,
                &rule.command,
                target,
                grant_id,
                mappings,
                *source,
                windows,
            )?,
            migration: None,
        })
    }
}

pub(super) fn parse_mappings(
    mappings: &[String],
    windows: bool,
) -> Result<Vec<shine_core::env::EnvVarSpec>> {
    let specs = crate::env::parse_env_specs(mappings)?;
    ensure!(
        !specs
            .iter()
            .any(|s| shine_core::env::is_runtime_env_target(&s.target, windows)),
        "proxy mappings cannot override SHINE_CONFIG_DIR or SHINE_PRESETS"
    );
    if windows {
        let mut targets = std::collections::BTreeSet::new();
        ensure!(
            specs
                .iter()
                .all(|s| targets.insert(s.target.to_ascii_uppercase())),
            "duplicate target variable on Windows"
        );
    }
    Ok(specs)
}

fn proof(
    root: &Path,
    command: &str,
    target: &Path,
    grant_id: &str,
    mappings: &[String],
    source: ProxySource,
    windows: bool,
) -> Result<String> {
    let id = uuid::Uuid::parse_str(grant_id).map_err(|_| anyhow::anyhow!(REBIND))?;
    ensure!(
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.hyphenated().to_string() == grant_id
            && !mappings.is_empty(),
        "{REBIND}"
    );
    let specs = parse_mappings(mappings, windows).map_err(|_| anyhow::anyhow!(REBIND))?;
    // Fixed-order JSON arrays preserve path spelling and mapping order. Equivalent
    // KEY and KEY=KEY produce the same pair. No resolved values enter the proof.
    let pairs: Vec<_> = specs.iter().map(|s| (&s.source, &s.target)).collect();
    let bytes = serde_json::to_vec(&(
        "shine.env-proxy.binding.v1",
        grant_id,
        root,
        command,
        target,
        FORMAT,
        pairs,
        source,
    ))
    .map_err(|_| anyhow::anyhow!(REBIND))?;
    Ok(format!("sha256:{}", shine_core::digest::sha256_hex(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRANT: &str = "7cd318e3-5b25-411b-a534-8184e580a5ce";
    // Independent compact JSON / SHA-256 vectors. Preserve the literal "/./".
    #[cfg(unix)]
    const VECTOR: (&str, &str, &str) = (
        "/røot",
        "/bin/./tool",
        "sha256:018c700315bd0b19da10246a480cf4e33b8014fa055b98635234a704ee0fd3a0",
    );
    #[cfg(windows)]
    const VECTOR: (&str, &str, &str) = (
        r"C:\røot",
        r"C:\bin\.\tool",
        "sha256:354aa1d830f601fda2aa8b9c182c046417381d5f62137d6a65ec86ce07573ded",
    );

    fn pair() -> (Config, ProxyManifest) {
        let (root, target, digest) = VECTOR;
        let mut config = Config::new_for_test(Path::new(root));
        config.env_proxy.push(
            toml::from_str(&format!(
                "command='demo'\ngrant_id='{GRANT}'\nmappings=['A','A=B']\nsource='inherit'\n"
            ))
            .unwrap(),
        );
        let record = toml::from_str(&format!(
            "[entries.demo]\nformat='bound-v1'\ntarget='{target}'\nbinding='{digest}'\n"
        ))
        .unwrap();
        (config, record)
    }

    #[test]
    fn f04_proxy_project_disable_restricts_a_bound_grant_without_repairing_it() {
        use super::super::rules::{Effective, View};
        let (mut config, manifest) = pair();
        let state = |config: &Config, windows| {
            View::read(config, windows)?
                .status(&manifest, "demo")
                .map(|(state, _)| state)
        };
        assert_eq!(state(&config, false).unwrap(), Effective::Enabled);
        config.project_proxy = Some(toml::from_str("disable=['DEMO']").unwrap());
        assert_eq!(state(&config, true).unwrap(), Effective::Disabled);
        assert_eq!(state(&config, false).unwrap(), Effective::Enabled);
        let view = View::read(&config, true).unwrap();
        assert!(view.project_toggle("demo", false).unwrap().is_none());
        let edit = view.project_toggle("demo", true).unwrap().unwrap();
        let edited = super::super::rules::render(
            "[proxy]\ndisable=['DEMO'] # keep\n",
            "demo",
            edit,
            false,
            true,
        )
        .unwrap();
        assert!(edited.contains("disable=[] # keep"), "{edited}");
        assert!(view.project_toggle("DEMO", true).is_err());
        config.project_proxy = Some(toml::from_str("disable=['demo','DEMO']").unwrap());
        assert!(
            state(&config, true)
                .unwrap_err()
                .to_string()
                .contains("ambiguous")
        );
        assert_eq!(state(&config, false).unwrap(), Effective::Disabled);
        config.env_proxy[0].command = "other".into();
        assert!(
            state(&config, false)
                .unwrap_err()
                .to_string()
                .contains("rebind")
        );
    }

    #[test]
    fn f03_proxy_binding_covers_each_semantic_input_but_not_switches() {
        let (mut config, manifest) = pair();
        let valid = |c: &Config| {
            matches!(
                manifest.association(c, "demo", false),
                Ok(Association::Bound(_))
            )
        };
        assert!(valid(&config));
        config.env_proxy[0].enabled = false;
        config
            .project_env_proxy
            .push(EnvProxyRule::legacy("demo", Vec::new(), false));
        config.env.insert("A".into(), "changed".into());
        assert!(valid(&config));
        let template = toml::to_string(&config.env_proxy[0]).unwrap();
        assert!(!template.contains("with"));
        let mut rule = toml::from_str::<EnvProxyRule>(&template).unwrap();
        assert_eq!(rule, config.env_proxy[0]);
        for (field, value, expected) in [
            ("mappings", "['A=A','A=B']", true),
            ("mappings", "['A=B','A']", false),
            ("mappings", "['OTHER=A','A=B']", false),
            ("mappings", "['A','A=C']", false),
            ("source", "'project'", false),
            ("grant_id", "'66ff2f6d-8796-452f-a480-7fbbb4c51cb0'", false),
        ] {
            let mut table = toml::from_str::<toml::Table>(&template).unwrap();
            table[field] =
                toml::from_str::<toml::Table>(&format!("value={value}")).unwrap()["value"].clone();
            config.env_proxy[0] = table.try_into().unwrap();
            assert_eq!(valid(&config), expected, "{field} {value}");
        }
        let mut moved = Config::new_for_test(&Path::new(VECTOR.0).join("other"));
        moved.env_proxy.push(rule.clone());
        assert!(!valid(&moved));
        config.env_proxy.clear();
        assert!(!valid(&config));
        config.env_proxy.push(rule.clone());
        config.env_proxy.push(rule.clone());
        assert!(!valid(&config));
        config.env_proxy.pop();
        rule.command = "Demo".into();
        config.env_proxy.push(rule);
        assert!(valid(&config));
        assert!(manifest.association(&config, "demo", true).is_err());
    }

    #[test]
    fn f03_proxy_mixed_generations_and_incomplete_receipts_never_match() {
        let (mut config, mut manifest) = pair();
        let receipt = toml::to_string(&manifest).unwrap();
        let (root, target, _) = VECTOR;
        for (field, new) in [
            ("target", root),
            ("target", "relative"),
            (
                "target",
                if cfg!(windows) {
                    r"C:\bin\tool"
                } else {
                    "/bin/tool"
                },
            ),
            ("format", "unsupported"),
            ("binding", "sha256:invalid"),
        ] {
            let mut table = toml::from_str::<toml::Table>(&receipt).unwrap();
            table["entries"]["demo"][field] = toml::Value::String(new.into());
            let changed: ProxyManifest = table.try_into().unwrap();
            assert!(changed.association(&config, "demo", false).is_err());
        }
        let item = manifest.entries.remove("demo").unwrap();
        assert!(manifest.association(&config, "demo", false).is_err());
        manifest
            .entries
            .insert("demo".into(), Receipt::Legacy(target.into()));
        assert!(manifest.association(&config, "demo", false).is_err());
        config.env_proxy[0] = EnvProxyRule::legacy("demo", vec!["A".into()], false);
        assert!(matches!(
            manifest.association(&config, "demo", false),
            Ok(Association::Legacy(Some(_)))
        ));
        manifest.entries.insert("demo".into(), item);
        assert!(manifest.association(&config, "demo", false).is_err());
        assert!(manifest.legacy_target("demo", false).is_err());
        assert!(toml::from_str::<ProxyManifest>(&format!("{receipt}\npublishing=true\n")).is_err());
    }

    #[test]
    fn f03_proxy_proof_rejects_invalid_ids_mappings_and_windows_alias_collisions() {
        let digest = |id, specs: &[&str], windows| {
            proof(
                Path::new(VECTOR.0),
                "demo",
                Path::new(VECTOR.1),
                id,
                &specs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                ProxySource::Inherit,
                windows,
            )
        };
        for id in ["", "not-a-grant", "00000000-0000-0000-0000-000000000000"] {
            assert!(digest(id, &["A"], false).is_err());
        }
        for specs in [&[][..], &["A", "B=A"], &["A="], &["\nPRIVATE_CANARY"]] {
            assert_eq!(digest(GRANT, specs, false).unwrap_err().to_string(), REBIND);
        }
        assert!(digest(GRANT, &["A", "B=a"], true).is_err());
        assert!(digest(GRANT, &["A", "B=a"], false).is_ok());
        for key in ["SHINE_CONFIG_DIR", "SHINE_PRESETS"] {
            assert!(digest(GRANT, &[key], false).is_err());
            let alias = format!("A={}", key.to_ascii_lowercase());
            assert!(digest(GRANT, &[&alias], true).is_err());
            assert!(digest(GRANT, &[&alias], false).is_ok());
            assert!(digest(GRANT, &[&format!("{key}=SAFE")], true).is_ok());
        }
    }
}
