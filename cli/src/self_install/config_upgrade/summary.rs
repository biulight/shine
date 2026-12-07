//! Pure domain-specific counters and the target-upgrade result; no approval authority.

use crate::{apps, colors, output, shells};
use shine_core::lifecycle::{LifecycleEffect, LifecycleOutcomeV1, LifecycleResultV1};
use std::collections::BTreeSet;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct TargetUpgradeSummary {
    pub(super) updated: usize,
    pub(super) other_updates: usize,
    pub(super) maintenance: bool,
    pub(super) user_modified: usize,
    pub(super) link_conflicts: usize,
    pub(super) failed: usize,
    pub(super) restart_hints: BTreeSet<String>,
}

impl TargetUpgradeSummary {
    pub(super) fn from_app(report: apps::AppUpgradeReport, lifecycle: &LifecycleResultV1) -> Self {
        Self {
            updated: changed_app_categories(lifecycle),
            other_updates: 0,
            maintenance: cache_updated(lifecycle),
            user_modified: preserved_app_resources(lifecycle),
            link_conflicts: 0,
            failed: app_upgrade_failure_count(&report),
            restart_hints: report.restart_hints,
        }
    }

    pub(super) fn from_shell(
        report: &shells::ShellUpgradeReport,
        lifecycle: &LifecycleResultV1,
    ) -> Self {
        Self {
            updated: changed_shell_categories(lifecycle),
            other_updates: usize::from(report.path_changed),
            maintenance: cache_updated(lifecycle),
            user_modified: 0,
            link_conflicts: lifecycle.summary().conflicts,
            failed: 0,
            restart_hints: BTreeSet::new(),
        }
    }

    pub(super) fn from_sys(
        report: &shine_core::runtime::SysUpgradeReport,
        lifecycle: &LifecycleResultV1,
    ) -> Self {
        Self {
            updated: 0,
            other_updates: lifecycle.summary().changed,
            maintenance: false,
            user_modified: lifecycle.summary().preserved + lifecycle.summary().conflicts,
            link_conflicts: 0,
            failed: report.failed,
            restart_hints: BTreeSet::new(),
        }
    }
}

pub(super) fn cache_updated(result: &LifecycleResultV1) -> bool {
    result
        .outcomes
        .iter()
        .any(|outcome| outcome.effects.contains(&LifecycleEffect::CacheWritten))
}

pub(super) fn config_upgrade_summary_parts(
    updated: usize,
    other_updates: usize,
    user_modified: usize,
    link_conflicts: usize,
    failed: usize,
) -> Vec<String> {
    let mut parts = Vec::new();
    let label = match (other_updates, updated) {
        (0, 1) => "preset updated",
        (0, _) => "presets updated",
        _ => "updated",
    };
    output::push_count(&mut parts, updated + other_updates, colors::green, label);
    output::push_count(
        &mut parts,
        user_modified,
        colors::yellow,
        "user-modified (kept)",
    );
    output::push_count(&mut parts, link_conflicts, colors::yellow, "link conflicts");
    output::push_count(&mut parts, failed, colors::red, "failed");
    parts
}

pub(super) fn app_upgrade_failure_count(report: &apps::AppUpgradeReport) -> usize {
    report.failed
}

pub(super) fn changed_shell_categories(result: &shine_core::lifecycle::LifecycleResultV1) -> usize {
    result
        .outcomes
        .iter()
        .filter(|outcome| {
            outcome.status == shine_core::lifecycle::LifecycleStatus::Changed
                && outcome.target.starts_with("shell/")
                && outcome.effects.iter().any(|effect| {
                    !matches!(effect, shine_core::lifecycle::LifecycleEffect::CacheWritten)
                })
        })
        .filter_map(|outcome| outcome.target.split('/').nth(1))
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

fn is_app_file_outcome(outcome: &LifecycleOutcomeV1) -> bool {
    // A conflict can have no effects. File names can also match cache or hook labels.
    outcome.target.starts_with("app/")
        && (outcome.effects.is_empty()
            || outcome.effects.iter().any(|effect| {
                !matches!(
                    effect,
                    LifecycleEffect::CacheWritten
                        | LifecycleEffect::CacheRemoved
                        | LifecycleEffect::CachePurged
                        | LifecycleEffect::CodeExecuted
                )
            }))
}

pub(super) fn changed_app_categories(result: &shine_core::lifecycle::LifecycleResultV1) -> usize {
    result
        .outcomes
        .iter()
        .filter(|outcome| {
            outcome.status == shine_core::lifecycle::LifecycleStatus::Changed
                && is_app_file_outcome(outcome)
        })
        .map(|outcome| outcome.target.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

pub(super) fn preserved_app_resources(result: &shine_core::lifecycle::LifecycleResultV1) -> usize {
    result
        .outcomes
        .iter()
        .filter(|outcome| {
            matches!(
                outcome.status,
                shine_core::lifecycle::LifecycleStatus::Preserved
                    | shine_core::lifecycle::LifecycleStatus::Conflict
            ) && is_app_file_outcome(outcome)
        })
        .count()
}

#[cfg(test)]
mod tests;
