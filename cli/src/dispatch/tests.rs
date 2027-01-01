use super::*;

#[test]
fn cli_parses_ssh_env_forwarding_before_destination() {
    let cli = Cli::try_parse_from([
        "shine",
        "ssh",
        "--with",
        "API_URL",
        "--with",
        "LOCAL_NAME=REMOTE_NAME",
        "--with-secret",
        "API_TOKEN",
        "-p",
        "2222",
        "dev",
        "printenv",
        "REMOTE_NAME",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Ssh {
            remote_shell,
            with,
            with_secret,
            args,
            ..
        } if remote_shell == RemoteShell::Posix
            && with == ["API_URL", "LOCAL_NAME=REMOTE_NAME"]
            && with_secret == ["API_TOKEN"]
            && args == ["-p", "2222", "dev", "printenv", "REMOTE_NAME"]
    ));
}

#[test]
fn cli_parses_windows_remote_shell_before_destination() {
    let cli = Cli::try_parse_from([
        "shine",
        "ssh",
        "--remote-shell",
        "windows",
        "--with-secret",
        "GH_TOKEN=TOKEN",
        "intel.mac.local",
        "cmd",
        "/c",
        "echo",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Ssh {
            remote_shell: RemoteShell::Windows,
            with_secret,
            args,
            ..
        } if with_secret == ["GH_TOKEN=TOKEN"]
            && args == ["intel.mac.local", "cmd", "/c", "echo"]
    ));
}

#[test]
fn cli_parses_direct_ssh_secret_broker() {
    let cli = Cli::try_parse_from([
        "shine",
        "ssh",
        "--secret-broker",
        "--secret-broker-policy",
        "/tmp/team-policy.toml",
        "--allow-secret",
        "API_TOKEN",
        "--allow-secret",
        "NPM_TOKEN=NODE_AUTH_TOKEN",
        "dev",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Ssh {
            secret_broker: true,
            secret_broker_policy,
            allow_secret,
            trust_remote_session: false,
            args,
            ..
        } if secret_broker_policy == [std::path::PathBuf::from("/tmp/team-policy.toml")]
            && allow_secret == ["API_TOKEN", "NPM_TOKEN=NODE_AUTH_TOKEN"]
            && args == ["dev"]
    ));
}

#[test]
fn cli_parses_remote_direct_broker_run() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "run",
        "--no-workspace",
        "--secret-broker",
        "--secret",
        "API_TOKEN",
        "--",
        "bun",
        "run",
        "build",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Run(cmd)
        } if cmd.no_workspace
            && cmd.secret_broker
            && cmd.secret == ["API_TOKEN"]
            && cmd.command == ["bun", "run", "build"]
    ));
}

#[test]
fn cli_parses_broker_policy_add() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "broker",
        "policy",
        "add",
        "--name",
        "dev-api",
        "--ssh-target",
        "dev",
        "--workspace",
        "/src/api/shine.workspace.toml",
        "--mode",
        "development",
        "--release",
        "API_TOKEN",
        "--",
        "bun",
        "run",
        "build",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Broker(_)
        }
    ));
}

#[test]
fn cli_parses_all_declared_broker_release() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "broker",
        "describe",
        "--mode",
        "production",
        "--release-all-declared",
        "--",
        "bun",
        "start",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Broker(cmd)
        } if matches!(
            &cmd.command,
            EnvBrokerSubcommand::Describe {
                release,
                release_all_declared: true,
                command,
                ..
            } if release.is_empty() && command.as_slice() == ["bun", "start"]
        )
    ));
}

#[test]
fn cli_rejects_mixed_or_missing_broker_release_selection() {
    for selection in [&["--release", "TOKEN", "--release-all-declared"][..], &[]] {
        let args = ["shine", "env", "broker", "describe", "--mode", "production"]
            .into_iter()
            .chain(selection.iter().copied())
            .chain(["--", "bun", "start"]);
        assert!(Cli::try_parse_from(args).is_err(), "{selection:?}");
    }
}

#[test]
fn cli_parses_trusted_remote_policy_update() {
    let cli = Cli::try_parse_from([
        "shine",
        "ssh",
        "--secret-broker-enroll",
        "--trust-remote-metadata",
        "--update-policy",
        "intel-shine-bot-production",
        "intel.mac.local",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Commands::Ssh {
            secret_broker_enroll: true,
            trust_remote_metadata: true,
            secret_broker_update_policy: Some(name),
            args,
            ..
        } if name == "intel-shine-bot-production" && args == ["intel.mac.local"]
    ));
}

#[test]
fn cli_parses_self_install_and_upgrade() {
    let cli = Cli::try_parse_from(["shine", "self", "install"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Self_ {
            command: SelfCommands::Install { dest: None }
        }
    ));

    let cli = Cli::try_parse_from(["shine", "self", "install", "--dest", "/tmp/shine"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Self_ {
            command: SelfCommands::Install { dest: Some(ref path) }
        } if path.as_path() == std::path::Path::new("/tmp/shine")
    ));

    let cli = Cli::try_parse_from(["shine", "self", "upgrade"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Self_ {
            command: SelfCommands::Upgrade { channel: None }
        }
    ));

    let cli = Cli::try_parse_from(["shine", "self", "upgrade", "--channel", "preview"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Self_ {
            command: SelfCommands::Upgrade {
                channel: Some(ReleaseChannel::Preview)
            }
        }
    ));
}

#[test]
fn cli_parses_update_flags_and_targets() {
    let cases: &[(Option<&str>, &[&str])] = &[
        (None, &[]),
        (None, &["--verbose"]),
        (None, &["--refresh-release"]),
        (None, &["--pull"]),
        (None, &["--diff"]),
        (None, &["--run-generators"]),
        (Some("proxy/setproxy"), &[]),
        (Some("proxy/setproxy"), &["--pull", "--diff"]),
        (Some("utils/shine-theme-sync"), &["--verbose"]),
    ];
    for &(expected_target, flags) in cases {
        let args = ["shine", "update"]
            .into_iter()
            .chain(expected_target)
            .chain(flags.iter().copied());
        let Commands::Update(UpdateCommand {
            target,
            pull,
            diff,
            verbose,
            refresh_release,
            run_generators,
        }) = Cli::try_parse_from(args).unwrap().command
        else {
            panic!("expected update command")
        };
        assert_eq!(target.as_deref(), expected_target, "{flags:?}");
        assert_eq!(pull, flags.contains(&"--pull"), "{flags:?}");
        assert_eq!(diff, flags.contains(&"--diff"), "{flags:?}");
        assert_eq!(verbose, flags.contains(&"--verbose"), "{flags:?}");
        assert_eq!(
            refresh_release,
            flags.contains(&"--refresh-release"),
            "{flags:?}"
        );
        assert_eq!(
            run_generators,
            flags.contains(&"--run-generators"),
            "{flags:?}"
        );
    }
    assert!(
        Cli::try_parse_from(["shine", "update", "proxy/setproxy", "--refresh-release"]).is_err()
    );
    assert!(Cli::try_parse_from(["shine", "update", "--refresh"]).is_err());
}

#[test]
fn upgrade_admin_hint_requires_an_explicit_refusal() {
    use crate::privilege::skip_admin_hint;
    use shine_core::runtime::AdminAuthorizationDenied;

    for skip in [false, true] {
        let cause =
            anyhow::Error::new(AdminAuthorizationDenied).context("Upgrade stopped during App");
        let error = skip_admin_hint(cause, skip);
        let message = format!("{error:#}");
        assert_eq!(message.matches("--skip-admin").count(), usize::from(!skip));
        assert!(!message.contains("shine upgrade --skip-admin"));
        assert!(message.contains("Upgrade stopped during App"));
        assert!(error.is::<AdminAuthorizationDenied>());
    }
    for cause in [
        anyhow::anyhow!("administrator permission was not granted"),
        std::io::Error::from(std::io::ErrorKind::PermissionDenied).into(),
    ] {
        let error = cause.context("opening /tmp/sudo/elevation");
        let original = format!("{error:#}");
        assert_eq!(format!("{:#}", skip_admin_hint(error, false)), original);
    }
}

#[test]
fn sys_admin_hint_depends_on_the_lifecycle_diagnostic() {
    use shine_core::lifecycle::{
        LifecycleOperation, LifecycleOutcomeV1, LifecycleResultV1, LifecycleStatus,
    };

    let mut report = LifecycleResultV1::new(LifecycleOperation::Upgrade, false);
    report.push(LifecycleOutcomeV1::new(
        "sys/sudo",
        None::<String>,
        LifecycleStatus::Failed,
        [],
    ));
    assert_eq!(sys::managed_summary(&report).unwrap().failed, 1);
    report.outcomes[0]
        .diagnostic_codes
        .push("sys_admin_not_authorized".into());
    let error = sys::managed_summary(&report).unwrap_err();
    assert!(error.is::<shine_core::runtime::AdminAuthorizationDenied>());
    assert!(!format!("{error:#}").contains("--skip-admin"));
}

#[test]
fn cli_parses_upgrade_flags_and_targets() {
    let cases: &[(Option<&str>, &[&str])] = &[
        (None, &[]),
        (None, &["--verbose"]),
        (None, &["--prune-stale"]),
        (None, &["--skip-admin"]),
        (None, &["--pull"]),
        (None, &["--verbose", "--full-plan"]),
        (Some("app/starship"), &["--review-keys"]),
        (Some("app/starship"), &[]),
    ];
    for &(expected_target, flags) in cases {
        let args = ["shine", "upgrade"]
            .into_iter()
            .chain(expected_target)
            .chain(flags.iter().copied());
        let Commands::Upgrade(UpgradeCommand {
            target,
            pull,
            verbose,
            full_plan,
            skip_admin,
            review_keys,
            prune_stale,
            yes,
        }) = Cli::try_parse_from(args).unwrap().command
        else {
            panic!("expected upgrade command")
        };
        assert_eq!(target.as_deref(), expected_target, "{flags:?}");
        assert_eq!(pull, flags.contains(&"--pull"), "{flags:?}");
        assert_eq!(verbose, flags.contains(&"--verbose"), "{flags:?}");
        assert_eq!(review_keys, flags.contains(&"--review-keys"));
        assert_eq!(skip_admin, flags.contains(&"--skip-admin"));
        assert_eq!(full_plan, flags.contains(&"--full-plan"), "{flags:?}");
        assert_eq!(prune_stale, flags.contains(&"--prune-stale"), "{flags:?}");
        assert!(!yes, "{flags:?}");
    }
    assert!(Cli::try_parse_from(["shine", "upgrade", "--full-plan"]).is_err());
    assert!(Cli::try_parse_from(["shine", "upgrade", "--yes", "--review-keys"]).is_err());
    assert!(Cli::try_parse_from(["shine", "app", "adopt-key", "demo", "file", "key"]).is_err());
}

#[test]
fn cli_list_kind_requires_available() {
    let cli = Cli::try_parse_from(["shine", "list", "--available", "app"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::List {
            available: true,
            kind: Some(ResourceKind::App),
        }
    ));
    assert!(Cli::try_parse_from(["shine", "list", "app"]).is_err());
}

#[test]
fn cli_parses_state_migrate_dry_run() {
    let cli = Cli::try_parse_from(["shine", "state", "migrate"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::State {
            command: StateCommands::Migrate(StateMigrateCommand {
                yes: false,
                dry_run: false,
                convert_project_disables: false,
                workspace: None
            })
        }
    ));

    let cli = Cli::try_parse_from([
        "shine",
        "state",
        "migrate",
        "--dry-run",
        "--convert-project-disables",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::State {
            command: StateCommands::Migrate(StateMigrateCommand {
                yes: false,
                dry_run: true,
                convert_project_disables: true,
                workspace: None
            })
        }
    ));
}

#[test]
fn lifecycle_commands_accept_yes_and_reject_dry_run_conflicts() {
    for args in [
        vec!["shine", "install", "app/demo", "--yes"],
        vec!["shine", "uninstall", "app/demo", "--yes"],
        vec!["shine", "upgrade", "--yes"],
        vec!["shine", "app", "install", "demo", "--yes"],
        vec!["shine", "app", "refresh", "demo", "--yes"],
        vec!["shine", "app", "uninstall", "demo", "--yes"],
        vec!["shine", "app", "artifact", "apply", "demo", "--yes"],
        vec!["shine", "app", "artifact", "remove", "demo", "--yes"],
        vec!["shine", "shell", "install", "demo", "--yes"],
        vec!["shine", "shell", "uninstall", "demo", "--yes"],
        vec!["shine", "sys", "enable", "demo", "--yes"],
        vec!["shine", "sys", "disable", "demo", "--yes"],
        vec!["shine", "sys", "refresh", "--yes"],
        vec!["shine", "sys", "detach", "--yes"],
    ] {
        assert!(Cli::try_parse_from(args).is_ok());
    }

    for args in [
        vec!["shine", "install", "app/demo", "--dry-run", "--yes"],
        vec!["shine", "uninstall", "app/demo", "--dry-run", "--yes"],
        vec!["shine", "app", "install", "demo", "--dry-run", "--yes"],
        vec!["shine", "app", "uninstall", "demo", "--dry-run", "--yes"],
        vec!["shine", "shell", "install", "demo", "--dry-run", "--yes"],
        vec!["shine", "shell", "uninstall", "demo", "--dry-run", "--yes"],
        vec!["shine", "sys", "enable", "demo", "--dry-run", "--yes"],
        vec!["shine", "sys", "disable", "demo", "--dry-run", "--yes"],
        vec!["shine", "sys", "refresh", "--dry-run", "--yes"],
        vec!["shine", "sys", "detach", "--dry-run", "--yes"],
    ] {
        assert!(Cli::try_parse_from(args).is_err());
    }
}

fn parse_preset(args: &[&str]) -> std::result::Result<PresetCommands, clap::Error> {
    let cli = Cli::try_parse_from(["shine", "preset"].into_iter().chain(args.iter().copied()))?;
    let Commands::Preset { command } = cli.command else {
        panic!("expected preset command for {args:?}")
    };
    Ok(command)
}

#[test]
fn cli_accepts_preset_commands() {
    use commands::PresetReportFormat::{Json, Text};
    use std::path::Path;

    assert!(matches!(
        parse_preset(&["pull"]).unwrap(),
        PresetCommands::Pull
    ));

    assert!(matches!(
        parse_preset(&["export"]).unwrap(),
        PresetCommands::Export(commands::ExportCommand {
            dir: None,
            force: false
        })
    ));

    assert!(matches!(
        parse_preset(&["copy", "app/surge"]).unwrap(),
        PresetCommands::Copy(commands::CopyCommand {
            target,
            force: false
        }) if target == "app/surge"
    ));

    assert!(matches!(
        parse_preset(&["copy", "shell/proxy", "--force"]).unwrap(),
        PresetCommands::Copy(commands::CopyCommand {
            target,
            force: true
        }) if target == "shell/proxy"
    ));
    assert!(parse_preset(&["copy"]).is_err());
    for invalid in [
        "surge",
        "app/",
        "/app/surge",
        "app/../surge",
        "app/surge/extra",
        "other/surge",
    ] {
        assert!(
            parse_preset(&["copy", invalid]).is_err(),
            "target should be rejected during CLI parsing: {invalid}"
        );
    }

    assert!(matches!(
        parse_preset(&["link", "/tmp/presets", "--create"]).unwrap(),
        PresetCommands::Link(commands::LinkCommand { create: true, .. })
    ));

    assert!(matches!(
        parse_preset(&["link", "/tmp/presets", "--live"]).unwrap(),
        PresetCommands::Link(commands::LinkCommand { live: true, .. })
    ));

    assert!(matches!(
        parse_preset(&["unlink"]).unwrap(),
        PresetCommands::Unlink
    ));

    assert!(matches!(
        parse_preset(&["schema", "--format", "json"]).unwrap(),
        PresetCommands::Schema { format: Json }
    ));

    assert!(matches!(
        parse_preset(&["validate"]).unwrap(),
        PresetCommands::Validate {
            path,
            format: Text,
        } if path == Path::new(".")
    ));
    assert!(matches!(
        parse_preset(&["validate", "presets/app/git/shine.toml", "--format", "json"]).unwrap(),
        PresetCommands::Validate {
            path,
            format: Json,
        } if path == Path::new("presets/app/git/shine.toml")
    ));

    let command = parse_preset(&[
        "lint",
        "presets/shell/agent",
        "--format",
        "json",
        "--deny-warnings",
    ])
    .unwrap();
    assert!(matches!(
        command,
        PresetCommands::Lint {
            path,
            format: Json,
            deny_warnings: true,
        } if path == Path::new("presets/shell/agent")
    ));

    let command = parse_preset(&[
        "plan",
        "presets/app/git",
        "--platform",
        "linux",
        "--format",
        "json",
    ])
    .unwrap();
    assert!(matches!(
        command,
        PresetCommands::Plan {
            path,
            platform: commands::PresetPlatform::Linux,
            format: Json,
        } if path == Path::new("presets/app/git")
    ));
    assert!(parse_preset(&["plan", "presets/app/git"]).is_err());

    assert!(matches!(
        parse_preset(&["test", "presets/app/git", "--format", "json"]).unwrap(),
        PresetCommands::Test {
            path,
            format: Json,
        } if path == Path::new("presets/app/git")
    ));

    let command = parse_preset(&[
        "pack",
        "presets/app/git",
        "--output",
        "/tmp/git.shine-preset.tar.gz",
        "--format",
        "json",
    ])
    .unwrap();
    assert!(matches!(
        command,
        PresetCommands::Pack {
            path,
            output,
            force: false,
            format: Json,
        } if path == Path::new("presets/app/git")
            && output == Path::new("/tmp/git.shine-preset.tar.gz")
    ));

    for legacy in ["export", "link", "unlink", "overlay", "pull"] {
        assert!(Cli::try_parse_from(["shine", legacy]).is_err());
    }
}

#[test]
fn cli_accepts_overlay_commands() {
    for create in [false, true] {
        let mut args = vec!["overlay", "link", "/tmp/presets"];
        if create {
            args.push("--create");
        }
        assert!(
            matches!(
                parse_preset(&args).unwrap(),
                PresetCommands::Overlay {
                    command: OverlayCommands::Link(OverlayLinkCommand {
                        path, git: None, create: parsed_create, ..
                    })
                } if parsed_create == create && path.as_deref() == Some(std::path::Path::new("/tmp/presets"))
            ),
            "{args:?}"
        );
    }

    let command = parse_preset(&[
        "overlay",
        "link",
        "--git",
        "https://example.com/overlay.git",
        "--branch",
        "main",
    ])
    .unwrap();
    assert!(matches!(
        command,
        PresetCommands::Overlay {
            command: OverlayCommands::Link(OverlayLinkCommand {
                path: None,
                git: Some(ref url),
                branch: Some(ref branch),
                ..
            })
        } if url == "https://example.com/overlay.git" && branch == "main"
    ));

    // A local PATH and --git are mutually exclusive.
    assert!(parse_preset(&["overlay", "link", "/tmp/x", "--git", "u"]).is_err());

    assert!(parse_preset(&["overlay", "unlink"]).is_ok());
    assert!(parse_preset(&["overlay", "info"]).is_ok());
    assert!(parse_preset(&["overlay", "show"]).is_err());
}

#[test]
fn cli_accepts_top_level_init_command() {
    let cli = Cli::try_parse_from(["shine", "init"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Init(InitCommand { yes: false })
    ));

    let cli = Cli::try_parse_from(["shine", "init", "--yes"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Init(InitCommand { yes: true })
    ));
}

#[test]
fn cli_parses_phone_identity_setup_and_rejects_other_identity_options() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "secret",
        "identity",
        "init",
        "--phone",
        "--label",
        "Work laptop",
        "--transport",
        "qr",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Secret(commands::EnvSecretCommand {
                command: EnvSecretSubcommand::Identity(commands::EnvIdentityCommand {
                    command: EnvIdentitySubcommand::Init {
                        phone: true,
                        label: Some(label),
                        transport: Some(commands::PhoneIdentityTransport::Qr),
                        ..
                    }
                })
            })
        } if label == "Work laptop"
    ));
    assert!(
        Cli::try_parse_from([
            "shine",
            "env",
            "secret",
            "identity",
            "init",
            "--phone",
            "--touch-id",
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from([
            "shine",
            "env",
            "secret",
            "identity",
            "init",
            "--transport",
            "adb",
        ])
        .is_err()
    );
}

#[test]
fn cli_accepts_env_list_reveal() {
    let cli = Cli::try_parse_from(["shine", "env", "list", "--reveal"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::List { reveal: true }
        }
    ));
    assert!(Cli::try_parse_from(["shine", "env", "show"]).is_err());
}

#[test]
fn cli_parses_env_secret_export_with_and_without_alias() {
    for (options, expected_alias) in [(&[][..], None), (&["--as", "AI_KEY"][..], Some("AI_KEY"))] {
        let argv = ["shine", "env", "secret", "export", "DEEPSEEK_API_KEY"];
        let cli = Cli::try_parse_from(argv.into_iter().chain(options.iter().copied())).unwrap();
        assert!(
            matches!(
                cli.command,
                Commands::Env {
                    command: EnvCommands::Secret(commands::EnvSecretCommand {
                        command: EnvSecretSubcommand::Export { key, alias }
                    })
                } if key == "DEEPSEEK_API_KEY" && alias.as_deref() == expected_alias
            ),
            "{options:?}"
        );
    }
}

#[test]
fn cli_accepts_env_secret_encrypt_without_recipient() {
    let cli =
        Cli::try_parse_from(["shine", "env", "secret", "encrypt", "--from", "MY_TOKEN"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Secret(commands::EnvSecretCommand {
                command: EnvSecretSubcommand::Encrypt(cmd)
            })
        } if cmd.recipients.is_empty() && cmd.from.as_deref() == Some("MY_TOKEN")
    ));
}

#[test]
fn cli_accepts_env_secret_encrypt_with_recipient() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "secret",
        "encrypt",
        "-r",
        "alice@example.com",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Secret(commands::EnvSecretCommand {
                command: EnvSecretSubcommand::Encrypt(cmd)
            })
        } if cmd.recipients == ["alice@example.com"]
    ));
}

#[test]
fn cli_accepts_workspace_env_secret_seal() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "secret",
        "seal",
        ".env.production.shine.toml",
        "--recipient",
        "alice@example.com",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Secret(commands::EnvSecretCommand {
                command: EnvSecretSubcommand::Seal(cmd)
            })
        } if cmd.file.as_deref() == Some(std::path::Path::new(".env.production.shine.toml"))
            && cmd.recipients == ["alice@example.com"]
    ));
}

#[test]
fn cli_accepts_workspace_dotenv_init() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "workspace",
        "init",
        "--from-dotenv",
        "--mode",
        "development",
        "--secret",
        "DATABASE_URL",
        "--dry-run",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Workspace(commands::EnvWorkspaceCommand {
                command: EnvWorkspaceSubcommand::Init(cmd)
            })
        } if cmd.from_dotenv
            && cmd.mode == ["development"]
            && cmd.secret == ["DATABASE_URL"]
            && cmd.dry_run
    ));
}

#[test]
fn cli_accepts_workspace_dotenv_export() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "workspace",
        "export",
        "--format",
        "dotenv",
        "--mode",
        "production",
        "--output",
        ".env.production.local",
        "--include-secrets",
        "--dry-run",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Workspace(commands::EnvWorkspaceCommand {
                command: EnvWorkspaceSubcommand::Export(cmd)
            })
        } if cmd.format == commands::EnvWorkspaceExportFormat::Dotenv
            && cmd.mode == "production"
            && cmd.output.as_deref() == Some(std::path::Path::new(".env.production.local"))
            && cmd.include_secrets
            && cmd.dry_run
    ));
}

#[test]
fn cli_requires_workspace_export_format() {
    let error = Cli::try_parse_from([
        "shine",
        "env",
        "workspace",
        "export",
        "--mode",
        "production",
        "--output",
        ".env.production.local",
    ])
    .unwrap_err();
    assert!(error.to_string().contains("--format <FORMAT>"));
}

#[test]
fn cli_accepts_workspace_env_run_trailing_command() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "run",
        "--mode",
        "production",
        "--",
        "bun",
        "run",
        "build",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Run(cmd)
        } if cmd.mode.as_deref() == Some("production")
            && cmd.with.is_empty()
            && cmd.command == ["bun", "run", "build"]
    ));
}

#[test]
fn cli_accepts_env_run_with_multiple_explicit_values() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "run",
        "--with",
        "TOKEN_A",
        "--with",
        "TOKEN_B=OTHER_TOKEN",
        "--",
        "bun",
        "run",
        "build",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Run(cmd)
        } if cmd.with == ["TOKEN_A", "TOKEN_B=OTHER_TOKEN"]
            && cmd.command == ["bun", "run", "build"]
    ));
}

#[test]
fn cli_accepts_env_run_no_workspace_with_explicit_values() {
    let cli = Cli::try_parse_from([
        "shine",
        "env",
        "run",
        "--no-workspace",
        "--with",
        "API_URL",
        "--",
        "bun",
        "tool.ts",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Env {
            command: EnvCommands::Run(cmd)
        } if cmd.no_workspace
            && cmd.with == ["API_URL"]
            && cmd.command == ["bun", "tool.ts"]
    ));
}

#[test]
fn cli_rejects_env_run_no_workspace_with_mode() {
    let error = Cli::try_parse_from([
        "shine",
        "env",
        "run",
        "--no-workspace",
        "--mode",
        "production",
        "--",
        "bun",
        "tool.ts",
    ])
    .unwrap_err();
    assert_eq!(
        error.kind(),
        clap::error::ErrorKind::ArgumentConflict,
        "--no-workspace must conflict with --mode"
    );
}

#[test]
fn cli_accepts_task_save_with_trailing_command() {
    let cli = Cli::try_parse_from([
        "shine",
        "task",
        "save",
        "port-3000",
        "--",
        "lsof",
        "-i",
        ":3000",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Task {
            command: TaskCommands::Save {
                name,
                force: false,
                cwd: None,
                command,
            }
        } if name == "port-3000" && command == ["lsof", "-i", ":3000"]
    ));
}

#[test]
fn cli_accepts_task_save_force_flag() {
    let cli = Cli::try_parse_from([
        "shine", "task", "save", "deploy", "--force", "--", "rsync", "-avz", "dist/",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Task {
            command: TaskCommands::Save {
                name,
                force: true,
                cwd: None,
                command,
            }
        } if name == "deploy" && command == ["rsync", "-avz", "dist/"]
    ));
}

#[test]
fn cli_accepts_task_save_with_cwd() {
    let cli = Cli::try_parse_from([
        "shine", "task", "save", "build", "--cwd", ".", "--", "cargo", "build",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::Task {
            command: TaskCommands::Save {
                name,
                force: false,
                cwd: Some(cwd),
                command,
            }
        } if name == "build" && cwd == std::path::Path::new(".") && command == ["cargo", "build"]
    ));
}

#[test]
fn cli_accepts_task_run_with_extra_args() {
    let cli = Cli::try_parse_from(["shine", "task", "run", "lsof-port", "--", ":3000"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Task {
            command: TaskCommands::Run(ref cmd)
        } if cmd.name == "lsof-port" && cmd.extra == [":3000"]
    ));
}

#[test]
fn cli_accepts_top_level_run_alias_with_hyphen_args() {
    let cli = Cli::try_parse_from(["shine", "run", "build", "--", "--flag"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Run(ref cmd) if cmd.name == "build" && cmd.extra == ["--flag"]
    ));

    let cli = Cli::try_parse_from(["shine", "run", "build"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Run(ref cmd) if cmd.name == "build" && cmd.extra.is_empty()
    ));
}

#[test]
fn cli_accepts_top_level_install_and_uninstall_commands() {
    let cli = Cli::try_parse_from(["shine", "install", "proxy"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Install { target, replace_managed: false, yes: false, .. } if target == "proxy"
    ));

    let cli =
        Cli::try_parse_from(["shine", "install", "app/starship", "--replace-managed"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Install { target, replace_managed: true, yes: false, .. } if target == "app/starship"
    ));

    let cli = Cli::try_parse_from(["shine", "uninstall", "starship"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Uninstall {
            target,
            force: false,
            dry_run: false,
            yes: false, .. } if target == "starship"
    ));
}

#[test]
fn cli_rejects_top_level_shims_without_category() {
    assert!(Cli::try_parse_from(["shine", "install"]).is_err());
    assert!(Cli::try_parse_from(["shine", "reinstall"]).is_err());
    assert!(Cli::try_parse_from(["shine", "uninstall"]).is_err());
}

#[test]
fn runtime_schema_warning_is_skipped_for_lifecycle_commands() {
    let init = Commands::Init(InitCommand { yes: false });
    let completions = Commands::Completions {
        command: CompletionCommands::Bash,
    };
    let state = Commands::State {
        command: StateCommands::Migrate(StateMigrateCommand {
            yes: false,
            dry_run: false,
            convert_project_disables: false,
            workspace: None,
        }),
    };
    let list = Commands::List {
        available: false,
        kind: None,
    };

    assert!(!should_warn_runtime_schema(&init));
    assert!(!should_warn_runtime_schema(&completions));
    assert!(!should_warn_runtime_schema(&state));
    assert!(should_warn_runtime_schema(&list));
    for domain in ["app", "shell", "sys"] {
        let cli = Cli::try_parse_from(["shine", domain, "recover"]).unwrap();
        assert!(!should_warn_runtime_schema(&cli.command));
    }
}

#[test]
fn cli_accepts_info_command() {
    let cli = Cli::try_parse_from(["shine", "info", "setproxy"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Info {
            target,
            diff: false,
            verbose: false,
            run_generators: false
        } if target == "setproxy"
    ));

    let cli = Cli::try_parse_from(["shine", "info", "app/surge", "--run-generators"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Info {
            target,
            run_generators: true,
            ..
        } if target == "app/surge"
    ));

    let cli = Cli::try_parse_from(["shine", "info", "setproxy", "--diff"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Info {
            target,
            diff: true,
            verbose: false,
            run_generators: false
        } if target == "setproxy"
    ));

    let cli = Cli::try_parse_from(["shine", "info", "setproxy", "--verbose"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Info {
            target,
            diff: false,
            verbose: true,
            run_generators: false
        } if target == "setproxy"
    ));

    let cli = Cli::try_parse_from(["shine", "info", "setproxy", "--diff", "--verbose"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Info {
            target,
            diff: true,
            verbose: true,
            run_generators: false
        } if target == "setproxy"
    ));
}

#[test]
fn top_level_info_routes_only_explicit_system_targets() {
    assert_eq!(
        system_info_item("sys/split-dns", false).unwrap(),
        Some("split-dns")
    );
    assert_eq!(system_info_item("split-dns", false).unwrap(), None);
    assert!(system_info_item("sys/", false).is_err());
    assert!(system_info_item("sys/split-dns", true).is_err());
}

#[test]
fn cli_accepts_shell_info_and_identity_list() {
    let cli = Cli::try_parse_from(["shine", "shell", "info", "proxy/setproxy"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Shell {
            command: ShellCommands::Info { target }
        } if target == "proxy/setproxy"
    ));

    assert!(Cli::try_parse_from(["shine", "env", "secret", "identity", "list"]).is_ok());
}

#[test]
fn cli_rejects_legacy_show_command() {
    let err = Cli::try_parse_from(["shine", "show", "setproxy"]).unwrap_err();
    assert!(err.to_string().contains("unrecognized subcommand 'show'"));
}

#[test]
fn cli_accepts_primary_authoring_and_artifact_spellings() {
    assert!(matches!(
        Cli::try_parse_from(["shine", "preset", "new", "app"])
            .unwrap()
            .command,
        Commands::Preset {
            command: PresetCommands::New {
                kind: PresetTemplateKind::App,
                unrestricted: false,
                force: false,
            }
        }
    ));
    assert!(matches!(
        Cli::try_parse_from(["shine", "preset", "new", "sys"])
            .unwrap()
            .command,
        Commands::Preset {
            command: PresetCommands::New {
                kind: PresetTemplateKind::Sys,
                unrestricted: false,
                force: false,
            }
        }
    ));
    assert!(matches!(
        Cli::try_parse_from(["shine", "preset", "new", "shell", "--unrestricted"])
            .unwrap()
            .command,
        Commands::Preset {
            command: PresetCommands::New {
                kind: PresetTemplateKind::Shell,
                unrestricted: true,
                force: false,
            }
        }
    ));
    assert!(matches!(
        Cli::try_parse_from(["shine", "app", "artifact", "apply", "surge"])
            .unwrap()
            .command,
        Commands::App {
            command: AppCommands::Artifact {
                command: AppArtifactCommands::Apply { app_id, .. }
            }
        } if app_id == "surge"
    ));
}

#[test]
fn cli_accepts_app_refresh_commands() {
    let cli = Cli::try_parse_from(["shine", "app", "refresh", "surge"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::App {
            command: AppCommands::Refresh {
                category,
                file: None,
                force: false,
                ..
            }
        } if category == "surge"
    ));

    let cli = Cli::try_parse_from([
        "shine",
        "app",
        "refresh",
        "surge",
        "subscription-proxies.conf",
        "--force",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Commands::App {
            command: AppCommands::Refresh {
                category,
                file: Some(file),
                force: true,
                ..
            }
        } if category == "surge" && file == "subscription-proxies.conf"
    ));
}

#[test]
fn cli_parses_recovery_consent_for_each_domain() {
    for domain in ["app", "shell", "sys"] {
        for consent in [false, true] {
            let args = ["shine", domain, "recover"]
                .into_iter()
                .chain(consent.then_some("--yes"));
            let cli = Cli::try_parse_from(args).unwrap();
            let parsed_yes = match (domain, cli.command) {
                (
                    "app",
                    Commands::App {
                        command: AppCommands::Recover { yes, .. },
                    },
                ) => yes,
                (
                    "shell",
                    Commands::Shell {
                        command: ShellCommands::Recover { yes, .. },
                    },
                ) => yes,
                (
                    "sys",
                    Commands::Sys {
                        command: SysCommands::Recover { yes, .. },
                    },
                ) => yes,
                _ => panic!("expected {domain} recover"),
            };
            assert_eq!(parsed_yes, consent, "{domain}");
        }
    }
}

#[test]
fn cli_rejects_removed_pre_1_0_compatibility_commands() {
    for args in [
        &["shine", "reinstall", "proxy"][..],
        &["shine", "shell", "reinstall", "proxy"],
        &["shine", "app", "reinstall", "ghostty"],
        &["shine", "shell", "init"],
        &["shine", "app", "init"],
        &["shine", "app", "build", "surge"],
        &["shine", "app", "unbuild", "surge"],
        &["shine", "sys", "init", "neovim"],
        &["shine", "env", "encrypt"],
        &["shine", "env", "decrypt", "TOKEN_SECRET"],
        &["shine", "env", "export", "TOKEN"],
        &["shine", "env", "seal"],
        &["shine", "env", "identity", "list"],
    ] {
        assert!(
            Cli::try_parse_from(args).is_err(),
            "accepted removed command: {args:?}"
        );
    }
}

#[test]
fn cli_rejects_install_force_options() {
    let err = Cli::try_parse_from(["shine", "shell", "install", "proxy", "--force"]).unwrap_err();
    assert!(err.to_string().contains("unexpected argument '--force'"));

    let err = Cli::try_parse_from(["shine", "app", "install", "ghostty", "--force"]).unwrap_err();
    assert!(err.to_string().contains("unexpected argument '--force'"));
}

#[test]
fn cli_accepts_sys_bootstrap_options() {
    let parse = |args: &str| {
        Cli::try_parse_from(
            ["shine", "sys", "bootstrap"]
                .into_iter()
                .chain(args.split_whitespace()),
        )
    };
    let none: &[&str] = &[];
    let ordered: &[&str] = &["rust", "mise"];
    for (args, expected_preset, positional, exact) in [
        ("", None, none, none),
        ("--verbose", None, none, none),
        ("--dry-run", None, none, none),
        ("--proxy", None, none, none),
        ("--preset recommended", Some("recommended"), none, none),
        (
            "--preset recommended --dry-run",
            Some("recommended"),
            none,
            none,
        ),
        ("rust mise", None, ordered, none),
        ("--item rust --item mise --yes", None, none, ordered),
    ] {
        let Commands::Sys {
            command:
                SysCommands::Bootstrap {
                    items,
                    exact_items,
                    preset,
                    verbose,
                    dry_run,
                    proxy,
                    yes,
                },
        } = parse(args).unwrap().command
        else {
            panic!("expected sys bootstrap: {args}")
        };
        assert_eq!(items, positional, "{args}");
        assert_eq!(exact_items, exact, "{args}");
        assert_eq!(preset.as_deref(), expected_preset, "{args}");
        for (flag, actual) in [
            ("--verbose", verbose),
            ("--dry-run", dry_run),
            ("--proxy", proxy),
            ("--yes", yes),
        ] {
            assert_eq!(
                actual,
                args.split_whitespace().any(|arg| arg == flag),
                "{args}: {flag}"
            );
        }
    }
    for conflict in [
        "mise --preset recommended",
        "rust --item mise",
        "--dry-run --yes",
    ] {
        assert!(parse(conflict).is_err(), "{conflict}");
    }
}

#[test]
fn sys_accepts_only_flat_commands() {
    for flag in ["--dry-run", "--diff"] {
        assert!(Cli::try_parse_from(["shine", "upgrade", flag]).is_err());
        assert!(
            Cli::try_parse_from(["shine", "sys", "refresh", flag, "--skip-admin"])
                .unwrap()
                .command
                .is_inspection()
        );
        assert!(Cli::try_parse_from(["shine", "sys", "refresh", flag, "--yes"]).is_err());
    }
    assert!(
        Cli::try_parse_from([
            "shine",
            "sys",
            "refresh",
            "--dry-run",
            "--diff",
            "--skip-admin"
        ])
        .is_ok()
    );

    for removed in ["profile", "init", "status", "apply", "uninstall"] {
        assert!(Cli::try_parse_from(["shine", "sys", removed]).is_err());
    }
    for removed in [
        "--force-profile",
        "--orphaned",
        "--managed",
        "--skip-system",
        "--shell-only",
        "--status",
    ] {
        for cmd in ["bootstrap", "refresh", "detach"] {
            assert!(Cli::try_parse_from(["shine", "sys", cmd, removed]).is_err());
        }
    }
    assert!(Cli::try_parse_from(["shine", "sys", "detach", "--dry-run"]).is_ok());
}

#[test]
fn cli_rejects_removed_sys_package_maintenance_commands() {
    assert!(Cli::try_parse_from(["shine", "sys", "update"]).is_err());
    assert!(Cli::try_parse_from(["shine", "sys", "upgrade"]).is_err());
}

#[test]
fn cli_accepts_sys_list_and_info() {
    let cli = Cli::try_parse_from(["shine", "sys", "list", "--all"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Sys {
            command: SysCommands::List { all: true }
        }
    ));

    let cli = Cli::try_parse_from(["shine", "sys", "info", "split-dns"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Sys {
            command: SysCommands::Info { ref item, .. }
        } if item == "split-dns"
    ));
}

#[test]
fn cli_accepts_sys_enable_and_disable() {
    let cli = Cli::try_parse_from(["shine", "sys", "enable", "split-dns", "--dry-run"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Sys {
            command: SysCommands::Enable {
                ref item,
                dry_run: true,
                yes: false, .. }
        } if item == "split-dns"
    ));

    let cli = Cli::try_parse_from(["shine", "sys", "disable", "split-dns"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Sys {
            command: SysCommands::Disable {
                ref item,
                dry_run: false,
                yes: false, .. }
        } if item == "split-dns"
    ));
}

#[test]
fn cli_completions_rejects_unsupported_shells() {
    assert!(Cli::try_parse_from(["shine", "completions", "elvish"]).is_err());
    assert!(Cli::try_parse_from(["shine", "completions", "fish"]).is_err());
}

#[test]
fn cli_rejects_removed_env_upgrade_commands() {
    assert!(Cli::try_parse_from(["shine", "env", "upgrade"]).is_err());
    assert!(Cli::try_parse_from(["shine", "env", "update"]).is_err());
    assert!(Cli::try_parse_from(["shine", "env", "path"]).is_err());
}

#[test]
fn cli_rejects_removed_check_commands() {
    assert!(Cli::try_parse_from(["shine", "check"]).is_err());
    assert!(Cli::try_parse_from(["shine", "check", "app"]).is_err());
    assert!(Cli::try_parse_from(["shine", "check", "shell"]).is_err());
}

#[test]
fn cli_rejects_removed_serve_commands() {
    assert!(Cli::try_parse_from(["shine", "serve"]).is_err());
    for subcommand in ["install", "start", "status", "url", "uninstall"] {
        assert!(Cli::try_parse_from(["shine", "serve", subcommand]).is_err());
    }
}

#[test]
fn cli_clears_legacy_serve_after_upgrade() {
    assert!(Cli::try_parse_from(["shine", "clear"]).is_err());
    assert!(Cli::try_parse_from(["shine", "clear", "all"]).is_err());
    let cli = Cli::try_parse_from(["shine", "clear", "serve"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Clear {
            command: ClearCommands::Serve
        }
    ));
}

#[test]
fn cli_rejects_removed_presets_subcommands() {
    assert!(Cli::try_parse_from(["shine", "presets"]).is_err());
    assert!(Cli::try_parse_from(["shine", "presets", "export"]).is_err());
    assert!(Cli::try_parse_from(["shine", "presets", "link", "/tmp/presets"]).is_err());
    assert!(Cli::try_parse_from(["shine", "presets", "unlink"]).is_err());
}

#[test]
fn cli_sys_refresh_accepts_options() {
    assert!(
        Cli::try_parse_from([
            "shine",
            "sys",
            "refresh",
            "--dry-run",
            "--verbose",
            "--skip-admin"
        ])
        .is_ok()
    );
    for args in [
        vec!["--yes", "--dry-run"],
        vec!["tool"],
        vec!["--shell", "bash"],
        vec!["--item", "tool"],
        vec!["--preset", "minimal"],
        vec!["--proxy"],
    ] {
        let mut command = vec!["shine", "sys", "refresh"];
        command.extend(args);
        assert!(Cli::try_parse_from(command).is_err());
    }
}
