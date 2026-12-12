#[cfg(unix)]
use std::path::PathBuf;

#[test]
fn agent_provider_config_is_embedded_auxiliary_data_on_every_platform() {
    use shine_core::runtime::RuntimePlatform;
    for platform in [
        RuntimePlatform::Macos,
        RuntimePlatform::Linux,
        RuntimePlatform::Windows,
    ] {
        let runtime = super::support::runtime(platform);
        let categories = runtime.shell_categories(Some("agent")).unwrap();
        let agent = categories.first().unwrap();
        assert_eq!(agent.files.len(), 1);
        assert_eq!(agent.files[0].command_name, "ccenv");
        assert_eq!(agent.files[0].source_rel, std::path::Path::new("cc.ts"));
        assert_eq!(
            runtime
                .presets()
                .get("shell/agent/cc.providers.toml")
                .unwrap(),
            include_bytes!("../../presets/shell/agent/cc.providers.toml")
        );
    }
}

#[test]
fn embedded_shell_metadata_includes_utils_and_describes_all_proxy_scripts() {
    let cats = super::support::runtime(shine_core::runtime::RuntimePlatform::Linux)
        .shell_categories(None)
        .unwrap();
    assert!(
        cats.iter().any(|c| c.name == "utils"),
        "utils category missing"
    );
    let proxy = cats
        .iter()
        .find(|c| c.name == "proxy")
        .expect("proxy category missing");
    assert!(!proxy.files.is_empty());
    for script in &proxy.files {
        assert!(
            !script.description.is_empty(),
            "{} should have a description",
            script.source_rel.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn copyfile_sends_only_complete_osc52_payloads() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let root = std::env::temp_dir().join(format!("shine-copyfile-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let script = cli::presets::read_embedded_asset_bytes("shell/utils/copyfile.sh").unwrap();
    fs::write(root.join("copyfile.sh"), script).unwrap();
    let input = root.join("sample file");
    let command = || {
        let mut cmd = Command::new("/bin/bash");
        cmd.current_dir(&root)
            .env_clear()
            .env("PATH", ".:/usr/bin:/bin")
            .args(["copyfile.sh", "sample file"]);
        cmd
    };
    let assert_rejected = || {
        let output = command().output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    };
    assert_rejected(); // Missing file.
    let binary: Vec<u8> = (0..=255).collect();
    for contents in [b"hello\n".as_slice(), &binary, b""] {
        fs::write(&input, contents).unwrap();
        let output = command().output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let expected = format!(
            "\x1b]52;c;{}\x07Copied file contents to local clipboard via OSC52: sample file\n",
            STANDARD.encode(contents)
        );
        assert_eq!(output.stdout, expected.as_bytes());
    }

    fs::write(&input, b"data").unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged test runners may still read mode-000 files.
    if fs::File::open(&input).is_err() {
        assert_rejected();
    }
    fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();

    for tool in ["base64", "tr"] {
        let stub = root.join(tool);
        fs::write(&stub, "#!/bin/sh\ncat >/dev/null\nprintf 'cGFy'\nexit 7\n").unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
        assert_rejected();
        fs::remove_file(stub).unwrap();
    }

    // Give printf a read-only descriptor so it cannot send the OSC sequence.
    let failed_write = command()
        .stdout(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert!(!failed_write.status.success(), "{failed_write:?}");
    assert!(!String::from_utf8_lossy(&failed_write.stderr).contains("echo:"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn proxy_scripts_fail_fast_when_not_sourced() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let preset_dir = manifest_dir.join("presets/shell/proxy");

    for script in ["set_proxy.sh", "uset_proxy.sh"] {
        let output = std::process::Command::new("bash")
            .arg(preset_dir.join(script))
            .output()
            .expect("proxy script should run under bash");

        assert!(
            !output.status.success(),
            "{script} should fail when executed directly"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("must be sourced"),
            "{script} should explain source requirement: {stderr}"
        );
    }
}

#[tokio::test]
async fn shipped_proxy_templates_report_missing_inputs_on_each_platform() {
    use shine_core::runtime::{RealHost, RuntimePlatform, plan_preset_path};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("presets");
    for platform in RuntimePlatform::ALL {
        let report = plan_preset_path(&RealHost, &root, &root.join("shell/proxy"), platform).await;
        assert!(report.valid && !report.ready, "{platform:?}: {report:?}");
        assert!(
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.steps)
                .any(|step| step.target == "shell/proxy/setproxy"
                    && step.diagnostic_codes == ["shell_template_inputs_missing"])
        );
    }
}
