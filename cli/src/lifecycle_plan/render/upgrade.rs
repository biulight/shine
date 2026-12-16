//! Target-oriented review for ready upgrades. Exceptional plans keep the full compact review.
use super::code_boundaries::{entry_name, trust_name};
use super::compact::{cache_summary, compact_app_maintenance_only, compact_step_line};
use super::permissions::{Layout, render_permission_summary};
use crate::lifecycle_plan::LifecyclePlanRequest;
use crate::lifecycle_plan::classification::{
    is_routine_cache_maintenance, is_routine_transaction_notice, upgrade_step_has_review_content,
};
use crate::output::escape_controls;
use shine_core::plan::{
    CodeBoundaryV2, CodeEntryKindV2, CodeSourceV2, CodeTargetRoleV2, CodeTimingV2,
    CodeTrustStateV2, PermissionSetV1, PermissionV1, PlanActionV1, PlanOperationV1, PlanStepKindV1,
    PlanStepV1, PlanV1,
};
use std::collections::BTreeMap;

fn preset(target: &str) -> Option<&str> {
    let (domain, name) = target.split_once('/')?;
    match (domain, name.split_once('/')) {
        ("shell", Some((category, command)))
            if !category.is_empty() && !command.is_empty() && !command.contains('/') =>
        {
            target.rsplit_once('/').map(|(preset, _)| preset)
        }
        ("shell" | "app" | "sys", None) if !name.is_empty() => Some(target),
        _ => None,
    }
}

fn step_line(step: &PlanStepV1) -> Option<String> {
    if step.target == "shell/profile" {
        return None;
    }
    let action = match step.action {
        PlanActionV1::Create => "Create",
        PlanActionV1::Update => "Update",
        PlanActionV1::Remove => "Remove",
        PlanActionV1::Execute => "Run during upgrade",
        // Only steps with reviewable diagnostics survive the no-op filter.
        PlanActionV1::None => return Some(compact_step_line(step)),
        PlanActionV1::Preserve | PlanActionV1::Blocked => return None,
    };
    let action = super::style_plan_action(step.action, action);
    let target = step.target.as_str();
    let command = target
        .strip_prefix("shell/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(_, name)| name);
    if let Some(name) = command
        && step.resource.as_deref() == Some("rendered-output")
        && matches!(step.action, PlanActionV1::Create | PlanActionV1::Update)
        && step.diagnostic_codes == ["shell_rendered_replace_transaction"]
    {
        return Some(format!(
            "{action} rendered output for {}",
            escape_controls(name)
        ));
    }
    // Snapshot work is a separate step from the hook or generator that uses it.
    let snapshot = match (step.action, step.diagnostic_codes.as_slice()) {
        (PlanActionV1::Create, [code]) if code == "app_execution_snapshot_materialization" => {
            Some("Prepare execution snapshot")
        }
        (PlanActionV1::Remove, [code]) if code == "app_execution_snapshot_cleanup" => {
            Some("Clean up execution snapshot")
        }
        _ => None,
    };
    if let Some(action) = snapshot
        && step.target.starts_with("app/")
    {
        return Some(format!(
            "{action}: {}",
            escape_controls(step.resource.as_deref()?)
        ));
    }
    if step
        .diagnostic_codes
        .iter()
        .any(|code| !is_routine_transaction_notice(code))
    {
        // The preset is known even when the diagnostic has no dedicated wording.
        return Some(compact_step_line(step));
    }
    Some(match (command, step.resource.as_deref()) {
        (Some(name), None) => format!("{action} command: {}", escape_controls(name)),
        (Some(name), Some("snapshot-receipt")) => {
            format!("{action} installation record for {}", escape_controls(name))
        }
        (Some(name), Some(resource)) => format!(
            "{action} {} · {}",
            escape_controls(name),
            escape_controls(resource)
        ),
        (None, Some("shared-snapshot")) if target.starts_with("shell/") => {
            format!("{action} shared files for this preset")
        }
        (_, Some(resource)) => format!("{action}: {}", escape_controls(resource)),
        (_, None) => format!("{action} managed configuration"),
    })
}

fn code_line(entry: &CodeBoundaryV2) -> String {
    let source = match entry.source {
        CodeSourceV2::ShineDistribution => "Built-in",
        CodeSourceV2::ExternalOrOverlay => "External or overlay",
    };
    let name = if entry.entry_kind == CodeEntryKindV2::ShellCommand {
        entry.target.rsplit('/').next().unwrap_or(&entry.target)
    } else {
        entry_name(entry.entry_kind)
    };
    let timing = match entry.timing {
        CodeTimingV2::ExecuteNow => "runs during this upgrade",
        CodeTimingV2::DeliverForLater => "runs only when invoked or sourced",
    };
    let mut line = format!("{source} code: {} {timing}", escape_controls(name));
    if entry.trust != CodeTrustStateV2::OperationConfirmation {
        line.push_str(&format!(" · {}", trust_name(entry.trust)));
    } else {
        line.push_str(" · approval required");
    }
    if entry.target_role == CodeTargetRoleV2::SharedResourceAffected {
        line.push_str(" · affected by shared code");
    }
    line
}

#[derive(Default)]
struct Section {
    changes: Vec<String>,
    effects: PermissionSetV1,
}

pub(super) fn render(visible: &[&(LifecyclePlanRequest, PlanV1)]) -> Option<Vec<String>> {
    let mut sections = Vec::new();
    let mut other_effects = Vec::new();
    let mut cache_effects = Vec::new();
    for (request, plan) in visible.iter().copied() {
        if plan.operation != PlanOperationV1::Upgrade || !plan.is_ready() {
            return None;
        }
        let mut targets = BTreeMap::<&str, Section>::new();
        for step in plan.steps.iter().filter(|step| {
            upgrade_step_has_review_content(step) && !is_routine_cache_maintenance(step)
        }) {
            if step.action == PlanActionV1::Preserve
                && step.resource.as_deref() == Some("shared-category-code")
                && step.diagnostic_codes.is_empty()
                && plan.code_boundaries.iter().any(|entry| {
                    entry.target == step.target && entry.target_role == CodeTargetRoleV2::Selected
                })
            {
                // The category step describes the file change. The code line below
                // names each selected command and its authorization.
                continue;
            }
            if step.kind == Some(PlanStepKindV1::ShellSharedCodeAffected)
                && step.action == PlanActionV1::Preserve
                && step.diagnostic_codes == ["shell_shared_code_target_affected"]
                && plan.code_boundaries.iter().any(|entry| {
                    entry.target == step.target
                        && entry.target_role == CodeTargetRoleV2::SharedResourceAffected
                })
            {
                targets
                    .entry(preset(&step.target)?)
                    .or_default()
                    .changes
                    .push(format!(
                        "Keep installed command: {}",
                        escape_controls(step.target.rsplit('/').next()?)
                    ));
                continue;
            }
            targets
                .entry(preset(&step.target)?)
                .or_default()
                .changes
                .push(step_line(step)?);
        }
        if targets.is_empty() && compact_app_maintenance_only(plan) {
            cache_effects.extend(render_permission_summary(
                plan,
                &plan.permissions.required,
                "    ",
                Layout::Upgrade,
            ));
            continue;
        }
        for entry in &plan.code_boundaries {
            targets
                .entry(preset(&entry.target)?)
                .or_default()
                .changes
                .push(code_line(entry));
        }
        // An unchanged preset can contribute permissions to a batch plan.
        let requested = match request {
            LifecyclePlanRequest::Shell(r) => r.target.as_ref().map(|name| format!("shell/{name}")),
            LifecyclePlanRequest::App(r) => r.target.as_ref().map(|name| format!("app/{name}")),
            LifecyclePlanRequest::Sys(r) => r.target.as_ref().map(|name| format!("sys/{name}")),
            _ => None,
        };
        let scoped = requested.as_deref().filter(|_| targets.len() == 1);
        let mut shared = PermissionSetV1::default();
        for permission in plan.permissions.required.iter() {
            if matches!(permission, PermissionV1::OpaqueCode { .. })
                && plan.code_boundaries.is_empty()
            {
                return None;
            }
            let mut groups = plan
                .filesystem_review
                .iter()
                .filter(|group| group.permissions.contains(permission));
            let owner = match (groups.next(), groups.next()) {
                (Some(group), None)
                    if group
                        .permissions
                        .iter()
                        .all(|p| plan.permissions.required.contains(p)) =>
                {
                    preset(&group.target).or(scoped)
                }
                (None, None) => scoped,
                _ => None,
            };
            if let Some(section) = owner.and_then(|owner| targets.get_mut(owner)) {
                section.effects.insert(permission.clone());
            } else {
                shared.insert(permission.clone());
            }
        }
        for (target, mut section) in targets {
            section.changes.extend(render_permission_summary(
                plan,
                &section.effects,
                "",
                Layout::Upgrade,
            ));
            sections.push((target, section.changes));
        }
        let effects = render_permission_summary(plan, &shared, "    ", Layout::Upgrade);
        if !effects.is_empty() {
            other_effects.push(format!("  {} · planned effects", request.section_label()));
            other_effects.extend(effects);
        }
    }
    let title = match sections.as_slice() {
        [] => return None,
        [(target, _)] => format!("Upgrade {}", escape_controls(target)),
        multiple => format!("Upgrade plan · {} presets", multiple.len()),
    };
    let mut lines = vec![crate::colors::bold(&title)];
    let multiple = sections.len() > 1;
    for (target, changes) in sections {
        if multiple {
            lines.push(String::new());
            lines.push(format!(
                "  {}",
                crate::colors::bold_cyan(&escape_controls(target))
            ));
        }
        let indent = if multiple { "    " } else { "  " };
        lines.extend(changes.into_iter().map(|line| format!("{indent}{line}")));
    }
    if let Some(cache) = cache_summary(visible) {
        lines.push(cache);
        lines.extend(cache_effects);
    }
    lines.extend(other_effects);
    lines.push(crate::colors::dim("Use --verbose for details."));
    Some(lines)
}
