use super::permission_name;
use shine_core::plan::PlanV1;

pub(in crate::lifecycle_plan) fn blocked_plan_error(
    plans: &[&PlanV1],
    diagnostics: &std::collections::BTreeSet<String>,
) -> String {
    if let Some(message) = blocked_plan_message(diagnostics) {
        return message.to_string();
    }

    let mut reasons = Vec::new();
    if plans.iter().any(|plan| {
        plan.code_analysis
            .iter()
            .any(|binding| !binding.scope.report.allowed)
    }) {
        reasons.push("code analysis blocked this operation; fix the reported declarations or source before retrying".into());
    }
    if diagnostics.contains("app_relocation_requires_upgrade") {
        reasons.push("an installed App file has moved in the preset; run `shine upgrade app/<category>` to review the relocation".into());
    }
    if diagnostics.contains("shell_rendering_conflict") {
        reasons.push("commands sharing a rendered Shell script must use the same transforms in the same order. Use separate source files for different transformations".into());
    }
    if diagnostics.contains("shell_shared_render_requires_category") {
        reasons.push("another command uses this rendered Shell script. Review the installed commands together with `shine upgrade shell/<category>` before retrying".into());
    }
    if diagnostics.contains("shell_snapshot_sibling_source_changed") {
        reasons.push("another installed command's source would change in the shared Shell snapshot. Review the whole category with `shine upgrade shell/<category>` before retrying".into());
    }
    if diagnostics.contains("shell_snapshot_contains_missing_preset") {
        reasons.push("a shared Shell snapshot still serves an installed command whose Preset is missing; restore its Preset or explicitly uninstall that command before replacing the snapshot".to_string());
    }
    if diagnostics.contains("sys_external_code_not_allowed") {
        reasons.push(
            "external Sys preset code is not trusted; review the trust targets listed in the plan"
                .to_string(),
        );
    }
    if diagnostics.contains("shell_legacy_launcher_requires_replacement") {
        reasons.push("an existing Shell launcher differs from its installation record or has no record. Inspect it, then review `shine upgrade shell/<category>` or retry installation with `--replace-managed`".into());
    }
    if diagnostics.contains("shell_foreign_launcher_conflict") {
        reasons.push("a Shell launcher has an ownership conflict; inspect the blocked target and resolve the conflict before retrying (existing files were preserved)".to_string());
    }
    let legacy_targets = |diagnostic: &str| {
        plans
            .iter()
            .flat_map(|plan| &plan.steps)
            .filter(|step| step.diagnostic_codes.iter().any(|code| code == diagnostic))
            .map(|step| step.target.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(crate::output::escape_controls)
    };
    for target in legacy_targets("app_legacy_overlay_metadata") {
        reasons.push(format!(
            "{target}: legacy v1 overlay metadata contains a recursive artifact hook that is incompatible with Shine 2. Remove or migrate only `{target}/shine.toml`; retain overlay payload files such as `merge.yaml` and `rules/`. `shine state migrate` does not modify Preset overlays"
        ));
    }
    for target in legacy_targets("app_legacy_metadata") {
        reasons.push(format!(
            "{target}: legacy v1 App metadata contains a recursive artifact hook that is incompatible with Shine 2. Migrate `{target}/shine.toml` to metadata schema v2 and remove the recursive hook; `shine state migrate` does not modify Preset metadata"
        ));
    }
    let external_app_and_shell_targets = plans
        .iter()
        .flat_map(|plan| &plan.steps)
        .filter(|step| {
            step.diagnostic_codes.iter().any(|code| {
                matches!(
                    code.as_str(),
                    "app_external_code_not_allowed"
                        | "shell_external_code_not_allowed"
                        | "shell_live_requires_development_trust"
                        | "shell_shared_code_target_trust_required"
                )
            })
        })
        .fold(
            std::collections::BTreeMap::<&str, bool>::new(),
            |mut targets, step| {
                *targets.entry(step.target.as_str()).or_default() |= step
                    .diagnostic_codes
                    .iter()
                    .any(|code| code == "shell_live_requires_development_trust");
                targets
            },
        );

    let missing = plans
        .iter()
        .flat_map(|plan| plan.permissions.missing_declarations.iter())
        .map(permission_name)
        .collect::<std::collections::BTreeSet<_>>();
    for (target, development) in external_app_and_shell_targets {
        let inspect = crate::trust::trust_command_hint("inspect", target);
        let grant = crate::trust::trust_command_hint("grant", target);
        let controls = target.chars().any(char::is_control);
        let inspect = if controls {
            inspect
        } else {
            format!("`{inspect}`")
        };
        let grant = if controls {
            if development {
                format!("{grant}, adding --development")
            } else {
                grant
            }
        } else if development {
            format!("`{grant} --development`")
        } else {
            format!("`{grant}`")
        };
        let target = crate::output::escape_controls(target);
        reasons.push(if development {
            format!("{target}: live Shell deployment requires development trust; run {inspect} to review the current scope. If you accept long-term authorization of future code from this local source, run {grant}; otherwise set `external_shell_mode = \"snapshot\"` and review again")
        } else {
            format!("{target}: external Preset code is not trusted; run {inspect} to review the current scope, then {grant} if you accept it")
        });
    }
    if !missing.is_empty() {
        reasons.push(format!(
            "effective Preset metadata is missing permission declarations for {}; update its `[permissions]` table",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }

    let uncomputable = plans
        .iter()
        .flat_map(|plan| plan.permissions.uncomputable_codes.iter())
        .filter(|code| !code.ends_with("_permission_declaration_missing"))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if !uncomputable.is_empty() {
        reasons.push(format!(
            "permissions could not be computed: {}",
            uncomputable.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }

    let message = "security Plan is blocked; no changes were made";
    if reasons.is_empty() {
        message.to_string()
    } else {
        format!("{message}:\n  - {}", reasons.join("\n  - "))
    }
}

pub(crate) const ADMIN_JSON_HANDOFF_NOTICE: &str = "An administrator-managed JSON file cannot take over a retiring path. Review the old installation separately before installing the replacement.";

pub(in crate::lifecycle_plan) fn blocked_plan_message(
    diagnostics: &std::collections::BTreeSet<String>,
) -> Option<&'static str> {
    let message = if diagnostics.contains("app_recovery_required") {
        "security Plan is blocked by an interrupted App operation; run `shine app recover` to review and resolve it"
    } else if diagnostics.contains("shell_recovery_required")
        || diagnostics.contains("shell_profile_recovery_required")
    {
        "security Plan is blocked by an interrupted Shell operation; run `shine shell recover` to review and resolve it"
    } else if diagnostics.contains("sys_recovery_required") {
        "security Plan is blocked by an interrupted Sys operation; run `shine sys recover` to review and resolve it"
    } else if diagnostics.contains("sys_recovery_receipt_conflict") {
        "Sys recovery is blocked because Sys ownership receipts conflict with the interrupted operation; resources and the operation journal were preserved"
    } else if diagnostics.contains("sys_recovery_resource_changed") {
        "Sys recovery is blocked because a managed Sys resource changed after the interrupted operation; the resource and operation journal were preserved"
    } else if diagnostics.contains("shell_recovery_launcher_changed") {
        "Shell recovery is blocked because a transaction-created launcher changed after the interrupted operation; the launcher and operation journal were preserved"
    } else if diagnostics.contains("shell_recovery_receipt_conflict") {
        "Shell recovery is blocked because Shell ownership receipts conflict with the interrupted operation; launchers and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_user_modified") {
        "App recovery is blocked because a managed file changed after the interrupted operation; the file and operation journal were preserved"
    } else if diagnostics.contains("app_recovery_backup_state_changed") {
        "App recovery is blocked because the managed destination or its backup changed after the interrupted operation; both paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_rollback_state_changed") {
        "App recovery is blocked because the managed destination or update rollback material changed after the interrupted operation; both paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_receipt_conflict") {
        "App recovery is blocked because App ownership receipts conflict with the interrupted operation; managed paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_opaque_action") {
        "App recovery is blocked because the interrupted operation contains an action that cannot be rolled back automatically; no changes were made"
    } else if diagnostics.contains("app_backup_restore_unavailable") {
        "Backup restoration requires the installed file and its recorded backup. Recover the missing file at its recorded path, then retry."
    } else if diagnostics.contains("app_admin_json_handoff_unsupported") {
        ADMIN_JSON_HANDOFF_NOTICE
    } else if diagnostics.contains("app_relocation_unsupported") {
        "This static App move has no supported relocation action. Uninstall the old installation before installing at the new destination."
    } else if diagnostics.contains("app_strategy_json_key_occupied") {
        "A newly declared JSON setting requires ownership review. Review the App install or upgrade before refreshing."
    } else if diagnostics.contains("app_strategy_backup_requires_restore") {
        "Uninstall the App to restore its original backup before installing the JSON merge preset."
    } else if diagnostics.contains("app_rollback_ownership_conflict") {
        "An App destination overlaps a reserved rollback path. Review the preset destinations and installation records."
    } else if diagnostics.contains("shine_state_reserved") {
        "This path is reserved for Shine state. Choose a different target path."
    } else if diagnostics.contains("shell_output_reserved") {
        "Shine's rendered/shell directory is reserved for Shell. Choose a different target path."
    } else if diagnostics.contains("shell_snapshot_unverified") {
        "Shine cannot verify the installed Shell snapshot. Check the original source, then back up and move the affected installed/shell/<category> directory aside before reinstalling."
    } else if diagnostics.contains("shell_cache_unverified") {
        "Shine cannot verify ownership of an existing Shell preset. Select the source explicitly with SHINE_PRESETS or move the conflicting files aside before retrying."
    } else if diagnostics.contains("shell_cache_ownership_conflict") {
        "Shell cache changes overlap an App or Sys file or transaction path. Review those installation and recovery records before retrying."
    } else if diagnostics.contains("app_cache_overlay_conflict") {
        "App cache writes overlap the preset overlay. Move the overlay outside the cache before retrying."
    } else if diagnostics.contains("app_destination_inside_cache") {
        "App destination is inside a disposable Shine cache. Change dest to a directory outside the App and Shell caches."
    } else if diagnostics.contains("app_cache_ownership_conflict") {
        "App cache changes overlap an App destination, backup or rollback path. Review the installation with its original preset source."
    } else if diagnostics.contains("app_file_directory_conflict") {
        "An App file, backup or rollback path is also required as a directory. Choose non-overlapping targets."
    } else if diagnostics.contains("app_path_alias_conflict") {
        "App paths alias the same file or transaction path. Review the preset destinations and installation records."
    } else if diagnostics.contains("shell_profile_rollback_occupied") {
        "A Shell profile needs updating, but its rollback path is occupied. Inspect the rollback file before retrying."
    } else if diagnostics.contains("sys_profile_owner_missing") {
        "Sys startup files remain without a verified owner. Inspect the generated scripts and startup blocks before retrying."
    } else if diagnostics.contains("sys_profile_configuration_conflict") {
        "This account already has a Sys owner. Run shine sys detach from that runtime first. If the directory was removed, review shine sys detach here."
    } else if diagnostics.contains("sys_profile_rollback_occupied") {
        "A Sys startup file needs updating, but its rollback path is occupied. Inspect the rollback file before retrying."
    } else if diagnostics.contains("sys_shell_profile_ownership_conflict") {
        "Shell profile changes overlap a Sys-managed file or pending transaction. Review the Sys installation and recovery records before retrying."
    } else if diagnostics.contains("app_shell_profile_ownership_conflict") {
        "Shell profile changes overlap an App-managed file or transaction path. Review the App installation records before retrying."
    } else if diagnostics.contains("app_sys_file_ownership_conflict") {
        "App and Sys claim overlapping file or transaction paths. Review the destinations and installation records before retrying."
    } else if diagnostics.contains("sys_observation_failed") {
        "Managed Sys checks are incomplete. Inspect the blocked item with shine sys info <ITEM> before retrying."
    } else if diagnostics.contains("sys_backup_requires_target") {
        shine_core::runtime::ManagedFileReceipt::BACKUP_REQUIRES_TARGET
    } else if diagnostics.contains("sys_file_ownership_conflict") {
        "Managed items claim overlapping file or transaction paths. Review their destinations and installation records before retrying."
    } else if diagnostics.contains("app_strategy_unowned_json") {
        "The installed receipt covers only selected JSON keys. Preserve the other settings before switching this destination to whole-file copy."
    } else if diagnostics.contains("app_json_receipt_with_backup") {
        "The installed JSON merge receipt also claims a whole-file backup. Inspect the original backup and destination before repairing the receipt."
    } else if diagnostics.contains("app_strategy_privilege_changed") {
        "Cannot switch App file strategies and administrator requirements together. Restore the original administrator requirements before retrying."
    } else if diagnostics.contains("app_json_destination_invalid") {
        "App JSON merge blocked. Back up the existing file and check that it contains a valid JSON object."
    } else if diagnostics.contains("app_recreation_privilege_changed") {
        "Cannot restore a missing App file or managed keys with changed administrator requirements. Restore the original preset permissions before retrying."
    } else if diagnostics.contains("app_personal_receipt_requires_upgrade") {
        "Only personal settings remain. Run `shine upgrade app/<category>` to update the installation record without creating a file."
    } else if diagnostics.contains("app_backup_occupied") {
        "security Plan is blocked because the App backup path already exists or is reserved by another resource; check the preset destinations and installation receipts"
    } else if diagnostics.contains("app_copy_destination_not_regular") {
        "App copy blocked. The destination must be a regular file. Symbolic links and directories are preserved."
    } else if diagnostics.contains("app_json_destination_not_regular") {
        "App JSON merge blocked. The destination must be a regular file. Symbolic links and directories are preserved."
    } else if diagnostics.contains("app_backup_source_not_regular") {
        "security Plan is blocked because backup-aware App creation requires an unowned regular file; the destination was preserved"
    } else if diagnostics.contains("app_update_rollback_occupied") {
        "security Plan is blocked because the App update rollback path already exists; the destination and existing rollback material were preserved"
    } else {
        return None;
    };
    Some(message)
}
