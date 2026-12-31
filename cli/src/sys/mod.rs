mod commands;
mod inspection;
mod refresh;
pub(crate) use inspection::{LiveSys, ProfileStatus, check_updates, profile_update, warn_removed};
pub(crate) use refresh::{
    execute as execute_sys_review, managed_request, managed_summary, migrate_profile,
    print_deferred,
};
pub use refresh::{handle_detach, handle_item, handle_refresh};
mod detect;
pub(crate) mod execution;
mod log_output;
mod managed;
mod model;
mod profile_commands;
mod recovery;
mod render;
pub(crate) use render::PACMAN_PREPARATION;
mod selection;

use model::{
    LoadedSysPreset, ResolvedSelection, SysDetection, SysDetectionProbe, SysDriverKind, SysInstall,
    SysItem, SysItemMode, SysItemOutcome, SysItemStatus, SysPackageProvider, SysUpdateRow,
    SysUpgradeReport,
};

use anyhow::Result;

pub(crate) use commands::print_list;
pub use commands::{BootstrapCliOptions, handle_info, handle_init, handle_list};
pub(crate) use detect::completion_os_id;
pub use detect::detect_os_id;
pub(crate) use managed::handle_upgrade_managed_with_result_prepared;
pub use managed::{handle_apply_approved, handle_uninstall_approved};
pub use profile_commands::{handle_profile_disable_approved, handle_profile_enable_approved};
pub use recovery::handle_recover_approved;

const SYS_TEMPLATE: &str = r#"# System bootstrap preset metadata for shine (schema v2).
version = 2
description = "My system bootstrap."
default_profile = "recommended"

[[items]]
id = "my-tool"
label = "My Tool"
description = "Install and configure my tool."
default = true
detect = { kind = "command", command = "my-tool", version_args = ["--version"] }
# Keep scripts inside this category. For Windows, use a .ps1 script instead.
install = { kind = "script", path = "install/my-tool.sh" }

# Optional author capability notes do not restrict the script. Declare environment inputs and
# administrator requirements when Shine must inject or elevate them.
# [items.permissions]
# schema_version = 1
# environment = [{ name = "API_TOKEN", sensitivity = "secret" }]

[profiles.recommended]
items = ["my-tool"]
"#;

pub async fn handle_init_template(force: bool, unrestricted: bool) -> Result<()> {
    let template = init_template(unrestricted);
    let (path, overwritten) = crate::preset_commands::write_template(force, &template)?;
    if overwritten {
        println!(
            "Updated sys preset template: {}",
            crate::output::escape_controls(&path.display().to_string())
        );
    } else {
        println!(
            "Created sys preset template: {}",
            crate::output::escape_controls(&path.display().to_string())
        );
    }
    Ok(())
}

fn init_template(unrestricted: bool) -> String {
    if unrestricted {
        format!(
            "{SYS_TEMPLATE}\n[permission_defaults]\nschema_version = 2\nopaque_code = \"unrestricted\"\n"
        )
    } else {
        SYS_TEMPLATE.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_template_does_not_require_a_permission_declaration() {
        let manifest = shine_core::runtime::parse_sys_manifest(SYS_TEMPLATE).unwrap();

        assert_eq!(manifest.items.len(), 1);
        assert!(manifest.items[0].permissions.is_none());
    }

    #[test]
    fn unrestricted_init_template_contains_valid_permission_defaults() {
        let manifest = shine_core::runtime::parse_sys_manifest(&init_template(true)).unwrap();
        let permissions = manifest.items[0].permissions.as_ref().unwrap();
        assert_eq!(permissions.schema_version, 2);
        assert!(permissions.opaque_code.is_some());
    }
}
