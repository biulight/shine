//! Shared, observation-free App resource transition policy.

use super::AppFile;
use crate::install::{AppEntry, AppInstallStrategy};
use crate::lifecycle::LifecycleOperation;
use crate::plan::PlanStepKindV1;
use std::path::Path;

/// The installed receipt defines which parts of this destination Shine can replace.
pub(super) fn strategy_conflict(
    entry: &AppEntry,
    desired: &AppInstallStrategy,
    destination: &Path,
    current: Option<&[u8]>,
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
        (AppInstallStrategy::JsonMerge { managed_keys }, AppInstallStrategy::Copy) => current
            .filter(|bytes| {
                !super::managed_json::parse_json_object(bytes, "expected installed JSON object")
                    .is_ok_and(|object| object.keys().all(|key| managed_keys.contains(key)))
            })
            .map(|_| "app_strategy_unowned_json"),
        (
            AppInstallStrategy::JsonMerge { managed_keys: old },
            AppInstallStrategy::JsonMerge { managed_keys: new },
        ) if new.iter().any(|key| !old.contains(key)) => current
            .filter(|bytes| {
                !super::managed_json::parse_json_object(bytes, "expected installed JSON object")
                    .is_ok_and(|object| {
                        new.iter()
                            .all(|key| old.contains(key) || !object.contains_key(key))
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
