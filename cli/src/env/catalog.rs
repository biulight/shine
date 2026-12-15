use crate::config::Config;
use crate::presets::{self, ENV_CATALOG_FILE};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use tokio::fs;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvMetadata {
    pub description: String,
    pub sensitive: bool,
}

#[derive(Deserialize)]
struct EnvCatalogToml {
    #[serde(default)]
    variables: Vec<EnvMetadataToml>,
}

#[derive(Deserialize)]
struct EnvMetadataToml {
    key: String,
    description: String,
    #[serde(default)]
    sensitive: bool,
}

pub(super) async fn load_user(config: &Config) -> Result<BTreeMap<String, EnvMetadata>> {
    if config.is_project_config() {
        load(&config.matching_user_settings().await?).await
    } else {
        load(config).await
    }
}

pub async fn load(config: &Config) -> Result<BTreeMap<String, EnvMetadata>> {
    if let Some(root) = config.checked_presets_overlay_dir()?
        && let Some(bytes) = presets::read_env_catalog(root, config.is_external_presets)?
    {
        return parse(&bytes);
    }

    if config.is_external_presets {
        let root = config.presets_dir();
        if config.allow_missing_presets_root {
            match fs::symlink_metadata(root).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(BTreeMap::new());
                }
                result => {
                    result.with_context(|| format!("inspecting catalog directory {root:?}"))?
                }
            };
        }
        return match presets::read_env_catalog(root, true)? {
            Some(bytes) => parse(&bytes),
            None => Ok(BTreeMap::new()),
        };
    }
    let embedded = presets::read_embedded_asset_bytes(ENV_CATALOG_FILE)
        .context("missing embedded env.toml")?;
    parse(&embedded)
}

fn parse(bytes: &[u8]) -> Result<BTreeMap<String, EnvMetadata>> {
    let parsed: EnvCatalogToml = toml::from_slice(bytes)
        .map_err(crate::config::config_parse_error)
        .context("failed to parse env.toml")?;
    let mut catalog = BTreeMap::new();
    for variable in parsed.variables {
        if variable.key.trim().is_empty() {
            bail!("env.toml contains an empty variable key");
        }
        if catalog
            .insert(
                variable.key.clone(),
                EnvMetadata {
                    description: variable.description,
                    sensitive: variable.sensitive,
                },
            )
            .is_some()
        {
            bail!(
                "env.toml contains duplicate variable key `{}`",
                variable.key
            );
        }
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn write_catalog(dir: &std::path::Path, contents: &str) {
        fs::create_dir_all(dir).await.unwrap();
        fs::write(dir.join("env.toml"), contents).await.unwrap();
    }

    #[tokio::test]
    async fn catalogs_follow_each_config_including_replaced_overlay_and_managed_availability() {
        let root = crate::test_support::make_temp_dir("shine-catalog").await;
        let a = root.join("a");
        let b = root.join("b");
        for (dir, key) in [(&a, "ONLY_A"), (&b, "ONLY_B")] {
            write_catalog(
                dir,
                &format!(
                    "[[variables]]\nkey = \"{key}\"\ndescription = \"overlay\"\nsensitive = true\n"
                ),
            )
            .await;
        }
        let base = Config::new_for_test(&root);
        let config_a = base
            .clone()
            .with_presets_overlay_dir_override(Some(a.clone()));
        let config_b = config_a.clone().with_presets_overlay_dir_override(Some(b));
        let builtin = parse(&presets::read_embedded_asset_bytes("env.toml").unwrap()).unwrap();
        for _ in 0..2 {
            assert_eq!(load(&base).await.unwrap(), builtin);
            for (config, key) in [(&config_a, "ONLY_A"), (&config_b, "ONLY_B")] {
                let catalog = load(config).await.unwrap();
                assert_eq!(catalog.len(), 1);
                assert!(catalog[key].sensitive);
            }
        }
        let managed =
            base.with_presets_overlay_git(Some("https://example.invalid/overlay.git".into()), None);
        assert_eq!(load(&managed).await.unwrap(), builtin);
        fs::rename(&a, root.join("overlay")).await.unwrap();
        assert!(load(&managed).await.unwrap().contains_key("ONLY_A"));
        let manual = managed.with_presets_overlay_dir_override(
            config_b.active_presets_overlay_dir().map(ToOwned::to_owned),
        );
        assert!(load(&manual).await.unwrap().contains_key("ONLY_B"));
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn external_catalog_remains_authoritative_and_invalid_overlay_fails() {
        let root = crate::test_support::make_temp_dir("shine-catalog-external").await;
        let mut config = Config::new_for_test(&root);
        config.is_external_presets = true;
        fs::create_dir_all(config.presets_dir()).await.unwrap();
        assert!(load(&config).await.unwrap().is_empty());
        write_catalog(
            config.presets_dir(),
            "[[variables]]\nkey = \"EXTERNAL\"\ndescription = \"external\"\n",
        )
        .await;
        assert!(load(&config).await.unwrap().contains_key("EXTERNAL"));
        let overlay = root.join("overlay");
        write_catalog(&overlay, "invalid TOML [").await;
        let mut config = config.with_presets_overlay_dir_override(Some(overlay));
        for external in [true, false] {
            config.is_external_presets = external;
            let error = load(&config).await.unwrap_err();
            assert!(
                error.to_string().contains("failed to parse env.toml"),
                "external={external}: {error:#}"
            );
        }
        fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn parses_catalog_metadata() {
        let catalog = parse(
            br#"
                [[variables]]
                key = "API_TOKEN"
                description = "API access token"
                sensitive = true
            "#,
        )
        .unwrap();

        assert_eq!(catalog["API_TOKEN"].description, "API access token");
        assert!(catalog["API_TOKEN"].sensitive);
    }

    #[test]
    fn rejects_duplicate_keys() {
        let error = parse(
            br#"
                [[variables]]
                key = "PORT"
                description = "First"
                [[variables]]
                key = "PORT"
                description = "Second"
            "#,
        )
        .unwrap_err();

        assert!(error.to_string().contains("duplicate variable key `PORT`"));
    }
}
