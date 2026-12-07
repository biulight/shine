//! Workspace-only source boundaries between the distribution and Core.
use std::path::Path;

#[test]
fn cli_domain_adapters_do_not_retain_legacy_mutation_or_metadata_fallbacks() {
    let repository_root = Path::new(env!("CARGO_MANIFEST_DIR"));

    for removed in [
        "cli/src/apps/hooks.rs",
        "cli/src/sys/bootstrap.rs",
        "cli/src/sys/resources.rs",
        "cli/src/sys/drivers/mod.rs",
        "cli/src/sys/drivers/managed_file.rs",
        "cli/src/sys/drivers/split_dns.rs",
        "cli/src/sys/profile.rs",
        "cli/src/sys/profile_blocks.rs",
        "cli/src/sys/profile_compose.rs",
    ] {
        assert!(
            !repository_root.join(removed).exists(),
            "legacy CLI domain implementation still exists: {removed}"
        );
    }

    for adapter in [
        "cli/src/apps/metadata.rs",
        "cli/src/shells/metadata.rs",
        "cli/src/preset_validation.rs",
        "cli/src/sys/profile_commands.rs",
    ] {
        let source = std::fs::read_to_string(repository_root.join(adapter)).unwrap();
        assert!(
            source.contains("core_runtime") || source.contains("shine_core::runtime"),
            "{adapter} must route through Core"
        );
        for forbidden in [
            "serde::Deserialize",
            "tokio::fs::write",
            "SysRunManifest::save",
        ] {
            assert!(
                !source.contains(forbidden),
                "{adapter} retains forbidden domain implementation `{forbidden}`"
            );
        }
    }

    assert_source_excludes(
        &repository_root.join("cli/src/bin_links.rs"),
        &[
            "launcher::*",
            "link_executables_with_names",
            "unlink_managed_command",
            "unlink_managed",
        ],
    );
    assert_source_excludes(
        &repository_root.join("cli/src/install_core/file_ops.rs"),
        &[
            "install_bytes_admin",
            "uninstall_entry_admin",
            " install_bytes,",
            " uninstall_entry,",
        ],
    );
}

fn assert_source_excludes(path: &Path, forbidden: &[&str]) {
    let source =
        std::fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    for &pattern in forbidden {
        assert!(
            !source.contains(pattern),
            "{} contains forbidden `{pattern}`",
            path.display()
        );
    }
}

#[test]
fn core_domain_sources_do_not_bypass_captured_hosts() {
    let repository_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core_root = repository_root.join("core");
    let runtime = core_root.join("src/runtime");
    assert_source_excludes(
        &repository_root.join("cli/src/core_runtime.rs"),
        &["fn collect_tree", "std::fs::read_dir", "std::fs::read("],
    );
    assert_source_excludes(&runtime.join("bootstrap.rs"), &["std::fs::", "std::env::"]);
    for module in [
        "validation.rs",
        "validation/source.rs",
        "validation/permissions.rs",
        "validation/destinations.rs",
        "validation/sys.rs",
    ] {
        assert_source_excludes(
            &runtime.join(module),
            &["std::fs::", "std::env::current_dir"],
        );
    }
    assert_source_excludes(&runtime.join("sys_bootstrap.rs"), &["script.is_file()"]);
    assert_source_excludes(
        &runtime.join("mod.rs"),
        &[
            "link_executables_with_names",
            "link_is_current,",
            "unlink_managed,",
            "unlink_managed_command,",
        ],
    );
    assert_source_excludes(
        &core_root.join("src/install/mod.rs"),
        &[" install_bytes,", " uninstall_entry,"],
    );
}
