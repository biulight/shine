//! Local ownership review. Plan and journal data carry key names only.
use anyhow::{Result, bail};
use shine_core::plan::PlanV1;
use shine_core::runtime::{
    AppFileInspection, AppInspectionOptions, CoreRuntime, NullObserver, RealHost,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::output::escape_controls;

// The digest binds each adoption to the installed file shown by the menu, including absence.
pub(super) type Adoptions = BTreeMap<(String, String, String), Option<String>>;

pub(super) fn offers_choice(step: &shine_core::plan::PlanStepV1, review_saved: bool) -> bool {
    step.json_keys.as_ref().is_some_and(|keys| {
        !keys.newly_personal.is_empty() || (review_saved && !keys.personal.is_empty())
    }) || (review_saved
        && step
            .diagnostic_codes
            .iter()
            .any(|c| c == "app_manual_refresh_required"))
}

#[derive(Default)]
pub(super) struct KeyReview {
    pub(super) adoptions: Adoptions,
    kept: Vec<String>,
    managed: Vec<String>,
}

impl KeyReview {
    pub(super) fn into_summary(self, plan: &PlanV1) -> Vec<String> {
        if self.kept.is_empty() && self.managed.is_empty() {
            return plan_summary(plan);
        }
        let mut lines = Vec::new();
        for (heading, rows) in [
            ("Settings kept on uninstall", self.kept),
            (
                "Settings Shine will manage and remove on uninstall",
                self.managed,
            ),
        ] {
            if !rows.is_empty() {
                lines.push(heading.to_owned());
                lines.extend(rows);
            }
        }
        lines
    }
}

pub(super) async fn choose(
    runtime: &CoreRuntime<RealHost>,
    plan: &PlanV1,
    review_saved: bool,
    all_categories: bool,
) -> Result<KeyReview> {
    let candidates: Vec<_> = plan
        .steps
        .iter()
        .filter(|step| offers_choice(step, review_saved))
        .collect();
    if candidates.is_empty() {
        return Ok(KeyReview::default());
    }
    let categories: BTreeSet<_> = candidates
        .iter()
        .filter_map(|s| s.target.strip_prefix("app/").map(str::to_owned))
        .collect();
    let files = runtime
        .inspect_apps_with_options(
            AppInspectionOptions {
                categories: categories.into_iter().collect(),
                run_generators: false,
            },
            &mut NullObserver,
        )
        .await?;

    let mut groups = Vec::new();
    for step in candidates {
        let Some(resource) = &step.resource else {
            continue;
        };
        let Some(file) = files.iter().find(|f| {
            Some(f.category.name.as_str()) == step.target.strip_prefix("app/")
                && f.file.source_rel.to_string_lossy() == resource.as_str()
        }) else {
            bail!("App file changed before ownership review. Review the upgrade again.");
        };
        let observed = file
            .current_content
            .as_deref()
            .map(shine_core::digest::sha256_hex);
        let mut offered = BTreeSet::new();
        if let Some(keys) = &step.json_keys
            && !keys.newly_personal.is_empty()
        {
            if observed != keys.destination_sha256 {
                bail!("App settings changed before ownership review. Review the upgrade again.");
            }
            offered.extend(&keys.newly_personal);
        }
        if review_saved {
            offered.extend(crate::apps::reviewable_personal_keys(file));
        }
        if !offered.is_empty() {
            groups.push((step, resource, file, observed, offered));
        }
    }

    let total: usize = groups.iter().map(|(_, _, _, _, keys)| keys.len()).sum();
    if total > 1 {
        let file_count = groups.len();
        let files_label = if file_count == 1 { "file" } else { "files" };
        if review_saved {
            eprintln!("Review {total} personal settings across {file_count} {files_label}.");
        } else {
            eprintln!(
                "The updated preset can now manage {total} settings you've already configured across {file_count} {files_label}."
            );
        }
        eprintln!("Choose which settings to keep personal and which to let Shine manage.");
        eprintln!("You'll review the full upgrade before anything is applied.");
    }

    let mut review = KeyReview::default();
    let mut index = 0;
    for (step, resource, file, observed, offered) in groups {
        let mut path = escape_controls(resource);
        if all_categories {
            path = format!("{} / {path}", escape_controls(&step.target));
        }
        let parse = |bytes: Option<&[u8]>| bytes.and_then(|b| serde_json::from_slice(b).ok());
        let current = parse(file.current_content.as_deref());
        let desired = parse(file.desired_content.as_deref());
        for key in offered {
            let name = escape_controls(key);
            index += 1;
            if total > 1 {
                eprintln!("\n[{index}/{total}] {path} / {name}");
            }
            let newly_personal = step
                .json_keys
                .as_ref()
                .is_some_and(|keys| keys.newly_personal.contains(key));
            if newly_personal && (total == 1 || review_saved) {
                eprintln!("The updated preset now includes {name} as a setting it can manage.");
            } else if !newly_personal {
                eprintln!("{name} was previously kept as a personal setting.");
            }

            let (current, suggested) = value_labels(file, key, current.as_ref(), desired.as_ref());
            let prompt = if total == 1 {
                format!("How should Shine handle {name} in {path}?")
            } else {
                "Who should manage this setting?".to_owned()
            };
            let row = format!("  {path} / {name}  ");
            match choose_setting(prompt, current.as_deref(), suggested.as_deref())? {
                Decision::Keep(effect) => review.kept.push(format!("{row}{effect}")),
                Decision::Adopt(effect) => {
                    review.managed.push(format!("{row}{effect}"));
                    review.adoptions.insert(
                        (step.target.clone(), resource.clone(), key.clone()),
                        observed.clone(),
                    );
                }
            }
        }
    }
    Ok(review)
}

// The selected effect is kept only for the final, local terminal summary.
enum Decision {
    Keep(String),
    Adopt(String),
}

fn choose_setting(
    prompt: String,
    current: Option<&str>,
    suggested: Option<&str>,
) -> Result<Decision> {
    let keep_effect = format!("Keep {}", current.unwrap_or("personal setting"));
    let (keep, adopt, adopt_effect) = match (current, suggested) {
        (Some(value), Some(to)) if value == to => {
            eprintln!("Your current value and the preset value are both {value}.");
            (
                "Keep this as my personal setting".to_owned(),
                "Let Shine manage this key".to_owned(),
                format!("Keep {value} and transfer ownership to Shine"),
            )
        }
        _ => {
            match (current, suggested) {
                (Some(from), Some(to)) => {
                    eprintln!("Your current value is {from}. The preset suggests {to}.")
                }
                (Some(from), None) => eprintln!("Your current value is {from}."),
                (None, Some(to)) => eprintln!("The preset suggests {to}."),
                (None, None) => {}
            }
            let keep = current.map_or_else(
                || "Keep my personal setting".to_owned(),
                |v| format!("Keep {v} as my personal setting"),
            );
            let preset = suggested.unwrap_or("the preset setting");
            let effect = match (current, suggested) {
                (Some(from), Some(to)) => format!("Change {from} to {to}"),
                _ => format!("Use {preset}"),
            };
            (
                keep,
                format!("Use {preset} and let Shine manage this key"),
                effect,
            )
        }
    };
    eprintln!("{prompt}");
    match dialoguer::Select::new()
        .items([
            format!("{keep} (default)"),
            format!("{adopt} (uninstalling will remove it)"),
            "Cancel this upgrade".to_owned(),
        ])
        .default(0)
        .interact_opt()?
    {
        Some(0) => Ok(Decision::Keep(keep_effect)),
        Some(1) => Ok(Decision::Adopt(adopt_effect)),
        _ => bail!("Upgrade cancelled before applying changes"),
    }
}

pub(super) fn matches_selection(plan: &PlanV1, choices: &Adoptions) -> bool {
    choices.iter().all(|((target, resource, key), observed)| {
        plan.steps.iter().any(|step| {
            &step.target == target
                && step.resource.as_ref() == Some(resource)
                && step.json_keys.as_ref().is_some_and(|keys| {
                    keys.adopted.contains(key) && &keys.destination_sha256 == observed
                })
        })
    })
}

// Only display plain numeric and boolean literals. Strings, structured settings and
// generated or templated values can contain credentials, URLs or expanded secrets.
fn value_labels(
    file: &AppFileInspection,
    key: &str,
    current: Option<&serde_json::Value>,
    desired: Option<&serde_json::Value>,
) -> (Option<String>, Option<String>) {
    if file
        .manifest_entry
        .as_ref()
        .is_some_and(|entry| entry.uses_env)
        || file.file.generator.is_some()
        || file.file.transforms.iter().any(|t| t == "template")
        || file.category.permissions.as_ref().is_some_and(|p| {
            p.environment.iter().any(|env| {
                env.name.eq_ignore_ascii_case(key)
                    && env.sensitivity == shine_core::plan::EnvironmentSensitivityV1::Secret
            })
        })
        || crate::env::commands::is_sensitive_env_key(key)
    {
        return Default::default();
    }
    let label = |document: Option<&serde_json::Value>| {
        document?
            .get(key)
            .filter(|v| v.is_number() || v.is_boolean())
            .map(ToString::to_string)
    };
    (label(current), label(desired))
}

fn plan_summary(plan: &PlanV1) -> Vec<String> {
    let mut lines = Vec::new();
    for step in &plan.steps {
        if let (Some(keys), Some(resource)) = (&step.json_keys, &step.resource) {
            let file = format!(
                "{}/{}",
                escape_controls(&step.target),
                escape_controls(resource)
            );
            for key in &keys.newly_personal {
                lines.push(format!(
                    "  {file}: keep personal setting {} (preserved on uninstall)",
                    escape_controls(key)
                ));
            }
            for key in &keys.adopted {
                lines.push(format!(
                    "  {file}: adopt preset setting {} (removed on uninstall)",
                    escape_controls(key)
                ));
            }
        }
    }
    lines
}
