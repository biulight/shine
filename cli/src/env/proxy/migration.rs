//! Review captured settings without loading the project environment or running a proxy.
use super::{
    Association, Config, FileSnapshot, OutputPath, ProxyManifest, Receipt, authorization,
    capture_sync, inspect_target, launcher, manifest_path, preferred_exe, rules,
    validate_install_command,
};
use crate::config::{EnvProxyRule, LegacyProject, ProxyMapping, config_parse_error};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;

const WINDOWS: bool = cfg!(windows);

struct Installed {
    command: String,
    target: PathBuf,
    identity: (PathBuf, same_file::Handle),
}

fn inspect(root: &Path, command: &str, target: &Path) -> Result<(PathBuf, same_file::Handle)> {
    let snapshots = launcher::paths(command, root, WINDOWS)?
        .iter()
        .map(|path| capture_sync(&path.resolved))
        .collect::<Result<Vec<_>>>()?;
    launcher::verify_grant(root, command, WINDOWS, &snapshots)?;
    ensure!(
        preferred_exe(target, WINDOWS)?.is_none(),
        "ambiguous proxy target"
    );
    inspect_target(target, &root.join("bin"))?.context("missing proxy target")
}

pub(crate) struct Evidence {
    pub lock: OutputPath,
    root: PathBuf,
    manifest: FileSnapshot,
    installed: Vec<Installed>,
}

impl Evidence {
    pub fn verify(&self) -> Result<()> {
        self.lock.verify()?;
        crate::persist::check_lock_file(&self.lock.resolved, "proxy lifecycle")?;
        ensure!(
            capture_sync(&manifest_path(&self.root))?.as_ref() == Some(&self.manifest)
                && self.installed.iter().all(|entry| inspect(
                    &self.root,
                    &entry.command,
                    &entry.target
                )
                .is_ok_and(|current| current == entry.identity)),
            "Proxy installation changed. Preview migration again."
        );
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Review {
    pub notices: Vec<String>,
    pub evidence: Option<Evidence>,
}

fn legacy_disable(value: &toml::Value) -> bool {
    let Ok(EnvProxyRule {
        enabled: false,
        mapping: ProxyMapping::Legacy { with },
        ..
    }) = value.clone().try_into()
    else {
        return false;
    };
    with.is_empty()
        || (with.iter().all(|item| !item.contains('='))
            && authorization::parse_mappings(&with, WINDOWS).is_ok())
}

fn command(value: &toml::Value) -> Option<&str> {
    value.get("command")?.as_str()
}

// List-only restrictions can outlive an installation. Report each duplicate once,
// using its first spelling even when Windows treats several spellings as one.
fn duplicate_disables<'a>(names: &[&'a str], windows: bool) -> impl Iterator<Item = &'a str> {
    let mut counts = BTreeMap::new();
    for &name in names {
        let key = if windows {
            name.to_ascii_lowercase()
        } else {
            name.to_owned()
        };
        counts.entry(key).or_insert((name, 0usize)).1 += 1;
    }
    counts
        .into_values()
        .filter_map(|(name, count)| (count > 1).then_some(name))
}

impl Review {
    pub fn prepare(config: &Config, document: &mut DocumentMut, convert: bool) -> Result<Self> {
        let project: toml::Table =
            toml::from_str(&document.to_string()).map_err(config_parse_error)?;
        let legacy = LegacyProject::detect(&project, config);
        let mut review = Self::default();
        let notes = &mut review.notices;
        if legacy.source || legacy.installation || legacy.overlay {
            notes.push("Project preset and install settings are ignored. Review old scripts because preset link and unlink now edit user settings.".into());
        }
        if legacy.overlay {
            notes.push("Project overlay ignored. Supply the required values in the project before relying on inherited credentials.".into());
        }
        if legacy.identity || config.identity_review_required() {
            notes.push("Review age identities. Choose absolute user paths and remove obsolete project overrides after confirmation.".into());
        }
        let (mut installed, snapshot) = review.candidates(config, &project, convert);
        // Remove in reverse document order so earlier indices stay valid.
        installed.sort_by_key(|(index, _)| std::cmp::Reverse(*index));
        let mut checked = Vec::new();
        for (index, entry) in installed {
            let mut edited = document.clone();
            rules::move_disable(&mut edited, index, &entry.command)?;
            // Neither the old bare mappings nor the new command contains '#'.
            // A lost marker means an attached note would disappear.
            if edited.to_string().matches('#').count() != document.to_string().matches('#').count()
            {
                review.notices.push(format!(
                    "proxy {}: keep the legacy disable and review attached comments.",
                    entry.command
                ));
                continue;
            }
            *document = edited;
            review.notices.push(format!(
                "proxy {}: move the legacy disable to proxy.disable in this project.",
                entry.command
            ));
            checked.push(entry);
        }
        if !checked.is_empty() {
            let root = config.shine_dir();
            review.evidence = Some(Evidence {
                lock: OutputPath::new(root, &root.join("proxy-lifecycle.lock"))?,
                root: root.to_owned(),
                manifest: snapshot.context("missing proxy manifest")?,
                installed: checked,
            });
        }
        Ok(review)
    }

    fn candidates(
        &mut self,
        config: &Config,
        project: &toml::Table,
        convert: bool,
    ) -> (Vec<(usize, Installed)>, Option<FileSnapshot>) {
        let notes = &mut self.notices;
        let rules = project.get("env_proxy").and_then(toml::Value::as_array);
        if project.contains_key("env_proxy") && rules.is_none() {
            notes.push("Unrecognized project proxy rules retained. Review them manually.".into());
        }
        let rules = rules.map_or(&[][..], Vec::as_slice);
        let disabled = rules::project_disables(project.get("proxy"), WINDOWS);
        if let Ok(list) = &disabled {
            for name in duplicate_disables(list, WINDOWS) {
                // Collisions with a legacy rule are already reported below.
                if !rules
                    .iter()
                    .filter_map(command)
                    .any(|old| old == name || (WINDOWS && old.eq_ignore_ascii_case(name)))
                {
                    notes.push(format!("proxy {name}: ambiguous project disables retained. Review duplicate entries in proxy.disable."));
                }
            }
        } else {
            notes.push("Invalid project proxy.disable retained. Review project settings.".into());
        }
        let root = config.shine_dir();
        let manifest = capture_sync(&manifest_path(root))
            .and_then(|snapshot| Ok((ProxyManifest::parse(snapshot.as_ref())?, snapshot)));
        let readable = manifest.is_ok();
        let (manifest, snapshot) = manifest.unwrap_or_default();
        if !readable {
            notes.push(
                "Cannot verify the proxy manifest. Restore matching records before conversion."
                    .into(),
            );
        }
        let pending = manifest.entries.values().any(|entry| {
            matches!(
                entry,
                Receipt::Bound {
                    migration: Some(_),
                    ..
                }
            )
        });
        if pending {
            notes.push(
                "Finish the interrupted proxy installation before converting project disables."
                    .into(),
            );
        }
        let names = config
            .env_proxy
            .iter()
            .map(|r| r.command.as_str())
            .chain(manifest.entries.keys().map(String::as_str))
            .chain(rules.iter().filter_map(command))
            .collect::<BTreeSet<_>>();
        if rules.iter().any(|rule| command(rule).is_none()) {
            notes.push("Project proxy entry without a command retained for manual review.".into());
        }
        let mut installed = Vec::new();
        for &name in &names {
            if validate_install_command(name, WINDOWS).is_err()
                || name.eq_ignore_ascii_case("shine")
                || name.eq_ignore_ascii_case("shine.exe")
            {
                notes.push("Invalid proxy command retained for manual review.".into());
                continue;
            }
            let note = |message: &str| format!("proxy {name}: {message}");
            let mut entries = rules
                .iter()
                .enumerate()
                .filter(|(_, r)| command(r) == Some(name));
            let entry = entries.next();
            // A project conflict prevents conversion, but the user installation
            // may still need a separate rebind after the conflict is resolved.
            let user = EnvProxyRule::unique_for_platform(&config.env_proxy, name, WINDOWS);
            let association = manifest.association(config, name, WINDOWS);
            if readable
                && matches!(&user, Ok(Some(rule)) if rule.command == name)
                && !matches!(association, Ok(Association::Bound(_)))
            {
                notes.push(note("review target and mappings, then explicitly rebind with shine env proxy install. No authorization migrated."));
            }
            if entries.next().is_some()
                || user.is_err()
                || names
                    .iter()
                    .any(|other| *other != name && other.eq_ignore_ascii_case(name))
                || (entry.is_some()
                    && disabled.as_ref().map_or(true, |list| {
                        list.iter().any(|n| n.eq_ignore_ascii_case(name))
                    }))
            {
                notes.push(note(
                    "ambiguous rules retained. Review duplicates and spelling.",
                ));
                continue;
            }
            if entry.is_some_and(|(_, value)| !legacy_disable(value)) {
                notes.push(note("project mapping retained. Review enabled, aliased or unsupported rules manually."));
                continue;
            }
            if !readable {
                notes.push(note(
                    "installation unverified. Review the manifest before migration.",
                ));
                continue;
            }
            let Ok(Association::Bound(target)) = association else {
                if matches!(user, Ok(None)) {
                    notes.push(note("no user rule. Review the installation manually. No authorization migrated."));
                }
                continue;
            };
            let Some((index, _)) = entry else { continue };
            if pending {
                notes.push(note("legacy disable retained pending installation."));
                continue;
            }
            if !convert {
                notes.push(note("legacy disable retained. After backup and retiring 2.x readers, preview with --convert-project-disables --dry-run."));
                continue;
            }
            let Ok(identity) = inspect(root, name, target) else {
                notes.push(note("legacy disable retained. Verify the launcher set and target before you rebind."));
                continue;
            };
            installed.push((
                index,
                Installed {
                    command: name.to_owned(),
                    target: target.to_owned(),
                    identity,
                },
            ));
        }
        (installed, snapshot)
    }
}

#[cfg(test)]
#[test]
fn f18_duplicate_disables_fold_case_only_on_windows() {
    let names = ["Demo", "demo", "DEMO", "other"];
    assert!(duplicate_disables(&names, false).next().is_none());
    assert_eq!(
        duplicate_disables(&names, true).collect::<Vec<_>>(),
        ["Demo"]
    );
}

#[cfg(test)]
#[test]
fn f18_duplicate_disables_with_a_legacy_rule_follow_platform_case_for_notices() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let config = Config::new_for_test(&root);
    for legacy in ["demo", "Demo"] {
        let text = format!(
            "[[env_proxy]]\ncommand='{legacy}'\nwith=[]\nenabled=false\n[proxy]\ndisable=['demo','demo']\n"
        );
        for convert in [false, true] {
            let mut doc = text.parse().unwrap();
            let review = Review::prepare(&config, &mut doc, convert).unwrap();
            assert!(review.evidence.is_none());
            assert_eq!(doc.to_string(), text);
            let notices = review.notices;
            let separate = !cfg!(windows) && legacy != "demo";
            assert_eq!(notices.len(), 1 + usize::from(separate), "{notices:?}");
            assert!(
                notices
                    .iter()
                    .any(|n| n.starts_with(&format!("proxy {legacy}: ambiguous rules")))
            );
            assert_eq!(
                notices
                    .iter()
                    .any(|n| n.starts_with("proxy demo: ambiguous project disables")),
                separate
            );
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn f18_duplicate_project_disables_are_reported_without_legacy_rules() {
    let root = crate::test_support::make_temp_dir("shine-project-disables").await;
    let config = bound_fixture(&root);
    for (names, duplicate) in [
        ("'demo'", None),
        ("'demo','Demo'", cfg!(windows).then_some("demo")),
        ("'demo','demo'", Some("demo")),
        ("'demo','other','other'", Some("other")),
    ] {
        let text = format!("[proxy]\ndisable=[{names}] # keep\n");
        for convert in [false, true] {
            let mut doc = text.parse().unwrap();
            let review = Review::prepare(&config, &mut doc, convert).unwrap();
            assert!(review.evidence.is_none());
            assert_eq!(doc.to_string(), text);
            if let Some(name) = duplicate {
                assert_eq!(review.notices.len(), 1, "{text} {:?}", review.notices);
                assert!(review.notices[0].starts_with(&format!("proxy {name}: ambiguous")));
            } else {
                assert!(review.notices.is_empty(), "{:?}", review.notices);
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(test)]
pub(crate) fn bound_fixture(root: &Path) -> Config {
    use std::fs;
    let write = |path: &Path, bytes: &[u8]| {
        fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let mut config = Config::new_for_test(root);
    let user = "schema_version=2\n[[env_proxy]]\ncommand='demo'\ngrant_id='7cd318e3-5b25-411b-a534-8184e580a5ce'\nmappings=['KEY']\nsource='project'\n";
    fs::write(config.global_config_path(), user).unwrap();
    config.env_proxy = toml::from_str::<Config>(user).unwrap().env_proxy;
    let target = root.join("example.exe");
    write(&target, b"inert fixture");
    let mut manifest = ProxyManifest::default();
    manifest.entries.insert(
        "demo".into(),
        Receipt::grant(root, &config.env_proxy[0], &target, WINDOWS).unwrap(),
    );
    fs::write(manifest_path(root), toml::to_string(&manifest).unwrap()).unwrap();
    fs::create_dir(config.bin_dir()).unwrap();
    let shims = launcher::grant_shims(root, "demo", WINDOWS).unwrap();
    for (path, bytes) in launcher::paths("demo", root, WINDOWS)
        .unwrap()
        .iter()
        .zip(shims)
    {
        write(&path.resolved, &bytes);
    }
    config
}
