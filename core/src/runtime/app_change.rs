//! Shared, observation-free App resource transition policy.

use super::AppFile;
use crate::install::{AppEntry, AppInstallStrategy};
use crate::lifecycle::LifecycleOperation;
use crate::plan::{AppJsonKeysV1, PlanStepKindV1, PlanV1};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) fn occupied_relocation(
    entry: Option<&AppEntry>,
    destination: &Path,
    exists: bool,
) -> bool {
    exists && entry.is_some_and(|entry| entry.destination != destination)
}

pub(super) fn app_file_modified(
    entry: Option<&AppEntry>,
    current: Option<&[u8]>,
    destination: &Path,
) -> bool {
    let (Some(entry), Some(bytes)) = (entry, current) else {
        return false;
    };
    if entry.install_strategy.has_only_personal_keys() {
        return false;
    }
    match super::app::installed_strategy_hash(&entry.install_strategy, bytes) {
        Ok(Some(hash)) => hash != entry.content_hash,
        Ok(None) => entry.destination != destination,
        Err(_) => true,
    }
}

pub(super) fn json_key_review(
    declared: &AppInstallStrategy,
    entry: &AppEntry,
    destination: &Path,
    current: Option<&[u8]>,
    adopt: &BTreeSet<String>,
) -> anyhow::Result<Option<AppJsonKeysV1>> {
    let (
        AppInstallStrategy::JsonMerge {
            managed_keys: declared,
            ..
        },
        AppInstallStrategy::JsonMerge {
            managed_keys: owned,
            personal_keys: saved,
        },
    ) = (declared, &entry.install_strategy)
    else {
        return Ok(None);
    };
    let mut review = AppJsonKeysV1 {
        destination_sha256: None,
        personal: saved.clone(),
        newly_personal: BTreeSet::new(),
        adopted: BTreeSet::new(),
    };
    let installed = if destination == entry.destination
        && declared
            .iter()
            .any(|k| !owned.contains(k) && !saved.contains(k))
    {
        current
            .map(|b| {
                super::managed_json::parse_json_object(
                    b,
                    "json-merge: destination must be a JSON object",
                )
            })
            .transpose()?
    } else {
        None
    };
    for key in declared {
        if saved.contains(key)
            || (!owned.contains(key) && installed.as_ref().is_some_and(|v| v.contains_key(key)))
        {
            if adopt.contains(key) {
                review.personal.remove(key);
                review.adopted.insert(key.clone());
            } else {
                review.personal.insert(key.clone());
                if !saved.contains(key) {
                    review.newly_personal.insert(key.clone());
                }
            }
        }
    }
    if !review.newly_personal.is_empty() || !review.adopted.is_empty() {
        review.destination_sha256 = current.map(crate::digest::sha256_hex);
    }
    Ok((!review.personal.is_empty() || !review.adopted.is_empty()).then_some(review))
}

impl AppJsonKeysV1 {
    // An explicit adoption or the first ownership review of a static source
    // can use its fallback without replacing an earlier generator result.
    pub(super) fn uses_static_fallback(&self, entry: &AppEntry) -> bool {
        !self.adopted.is_empty() || (!entry.uses_env && !self.newly_personal.is_empty())
    }

    pub(super) fn validate_destination(&self, current: Option<&[u8]>) -> anyhow::Result<()> {
        if (!self.adopted.is_empty() || !self.newly_personal.is_empty())
            && current.map(crate::digest::sha256_hex) != self.destination_sha256
        {
            anyhow::bail!("JSON settings changed after ownership review; review the plan again");
        }
        Ok(())
    }
}

impl AppFile {
    pub(super) fn privilege_conflict(
        &self,
        entry: &AppEntry,
        current: Option<&[u8]>,
    ) -> Option<&'static str> {
        if entry.requires_admin == self.requires_admin {
            return None;
        }
        if let Some(bytes) = current {
            if entry.install_strategy.is_copy() != self.install_strategy.is_copy() {
                return Some("app_strategy_privilege_changed");
            }
            if !matches!(
                super::app::installed_strategy_hash(&entry.install_strategy, bytes),
                Ok(None)
            ) {
                return None;
            }
        }
        Some("app_recreation_privilege_changed")
    }

    pub(in crate::runtime) fn copy_replaces_personal_keys<'a>(
        &self,
        entry: &'a AppEntry,
        destination: &Path,
    ) -> Option<&'a BTreeSet<String>> {
        match (&self.install_strategy, &entry.install_strategy) {
            (AppInstallStrategy::Copy, AppInstallStrategy::JsonMerge { personal_keys, .. })
                if entry.destination == destination =>
            {
                Some(personal_keys)
            }
            _ => None,
        }
    }

    // Retiring keys or recording additional personal exceptions never adopts a key.
    pub(super) fn reduces_json_ownership(&self, entry: &AppEntry) -> bool {
        matches!((&entry.install_strategy, &self.install_strategy),
            (AppInstallStrategy::JsonMerge { managed_keys: old, personal_keys: saved },
             AppInstallStrategy::JsonMerge { managed_keys: new, personal_keys: personal })
             if (new.len() < old.len() || personal.len() > saved.len())
                && saved.is_subset(personal) && new.iter().all(|key| old.contains(key)))
    }

    pub(super) fn can_reduce_ownership_without_write(&self, entry: &AppEntry) -> bool {
        !self.requires_admin && !entry.requires_admin && self.reduces_json_ownership(entry)
    }

    pub(in crate::runtime) fn keeps_personal_file(
        &self,
        entry: &AppEntry,
        destination: &Path,
    ) -> bool {
        entry.destination == destination && self.has_unchanged_personal_ownership(entry)
    }

    /// Before applying the receipt's exceptions, compare the declared keys to the saved set.
    pub(super) fn declares_only_saved_personal_keys(&self, entry: &AppEntry) -> bool {
        matches!((&entry.install_strategy, &self.install_strategy),
            (AppInstallStrategy::JsonMerge { personal_keys: saved, .. },
             AppInstallStrategy::JsonMerge { managed_keys: declared, .. })
             if !saved.is_empty() && declared.iter().all(|key| saved.contains(key)))
    }

    pub(super) fn only_saved_personal_keys(&self, entry: &AppEntry) -> bool {
        entry.install_strategy.has_only_personal_keys()
            && self.declares_only_saved_personal_keys(entry)
    }

    pub(in crate::runtime) fn has_unchanged_personal_ownership(&self, entry: &AppEntry) -> bool {
        self.install_strategy.has_only_personal_keys()
            && self.install_strategy == entry.install_strategy
    }

    pub(super) fn apply_json_review(&mut self, review: &AppJsonKeysV1) {
        if let AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys,
        } = &mut self.install_strategy
        {
            managed_keys.retain(|key| !review.personal.contains(key));
            personal_keys.clone_from(&review.personal);
        }
    }

    pub(super) fn reviewed_json_keys<'a>(
        &self,
        plan: &'a PlanV1,
        target: &str,
    ) -> Option<&'a AppJsonKeysV1> {
        self.plan_steps(plan, target)
            .find_map(|s| s.json_keys.as_deref())
    }
}

/// The installed receipt defines which parts of this destination Shine can replace.
pub(super) fn strategy_conflict(
    entry: &AppEntry,
    desired: &AppInstallStrategy,
    destination: &Path,
    current: Option<&[u8]>,
    adopted: Option<&BTreeSet<String>>,
) -> Option<&'static str> {
    if entry.destination != destination {
        return None;
    }
    match (&entry.install_strategy, desired) {
        (AppInstallStrategy::Copy, AppInstallStrategy::JsonMerge { .. })
            if entry.backup.is_some() =>
        {
            Some("app_strategy_backup_requires_restore")
        }
        (AppInstallStrategy::JsonMerge { managed_keys, .. }, AppInstallStrategy::Copy) => current
            .filter(|bytes| {
                !super::managed_json::parse_json_object(bytes, "expected installed JSON object")
                    .is_ok_and(|object| object.keys().all(|key| managed_keys.contains(key)))
            })
            .map(|_| "app_strategy_unowned_json"),
        (
            AppInstallStrategy::JsonMerge {
                managed_keys: old, ..
            },
            AppInstallStrategy::JsonMerge {
                managed_keys: new, ..
            },
        ) if new.iter().any(|key| !old.contains(key)) => current
            .filter(|bytes| {
                !super::managed_json::parse_json_object(bytes, "expected installed JSON object")
                    .is_ok_and(|object| {
                        new.iter().all(|key| {
                            old.contains(key)
                                || adopted.is_some_and(|keys| keys.contains(key))
                                || !object.contains_key(key)
                        })
                    })
            })
            .map(|_| "app_strategy_json_key_occupied"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StaticAppRelocation {
    File,
    Json,
}

impl StaticAppRelocation {
    pub(super) fn step_kind(self) -> PlanStepKindV1 {
        match self {
            Self::File => PlanStepKindV1::AppFileRelocation,
            Self::Json => PlanStepKindV1::AppJsonRelocation,
        }
    }
}

pub(super) fn static_app_relocation(
    operation: LifecycleOperation,
    force: bool,
    file: &AppFile,
    entry: &AppEntry,
    destination: &Path,
) -> Option<StaticAppRelocation> {
    if operation != LifecycleOperation::Upgrade
        || force
        || file.generator.is_some()
        || entry.destination == destination
    {
        return None;
    }
    match (&entry.install_strategy, &file.install_strategy) {
        (AppInstallStrategy::Copy, AppInstallStrategy::Copy) => Some(StaticAppRelocation::File),
        (AppInstallStrategy::JsonMerge { .. }, AppInstallStrategy::JsonMerge { .. })
            if entry.backup.is_none() && !entry.requires_admin && !file.requires_admin =>
        {
            Some(StaticAppRelocation::Json)
        }
        _ => None,
    }
}
