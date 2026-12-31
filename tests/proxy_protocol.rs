//! F12. Cross real CLIs with independently reconstructed installation images.
#![cfg(unix)]

use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const CURRENT: &str = env!("CARGO_BIN_EXE_shine");
const ID: &str = "7cd318e3-5b25-411b-a534-8184e580a5ce";

struct Fixture(PathBuf);

#[test]
fn f17_proxy_migration_rebind_and_repair_require_the_reviewed_executable() {
    let f = Fixture::new(Path::new(CURRENT));
    f.image(false, false, "user-off");
    let state = f.state();
    let cfg = state.join("config.toml");
    let record = state.join("proxy-manifest.toml");
    let read = || [&cfg, &record, &f.wrapper()].map(|p| fs::read(p).unwrap());
    let proxy = |args: &[&str]| {
        let mut c = f.command(Path::new(CURRENT), false);
        c.arg("--config-dir")
            .arg(&state)
            .args(["env", "proxy"])
            .args(args);
        c
    };
    let install = [
        "install",
        "demo",
        "--with",
        "TOKEN=CHILD",
        "--source",
        "project",
    ];
    let initial = read();
    for target in [
        None,
        Some(PathBuf::from("demo")),
        Some(f.0.join("tools/other")),
    ] {
        let mut c = proxy(&install);
        if let Some(path) = target {
            c.arg("--expect-target").arg(path);
        }
        let out = c.output().unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("--expect-target"),
            "{out:?}"
        );
        assert_eq!(read(), initial);
    }
    let authorize = || {
        let out = proxy(&install)
            .arg("--expect-target")
            .arg(f.0.join("tools/demo"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("project"));
    };
    authorize();
    let [user, receipt, shim] = read();
    let rule: toml::Table = toml::from_str(std::str::from_utf8(&user).unwrap()).unwrap();
    let rule = &rule["env_proxy"][0];
    assert_eq!(rule["source"].as_str(), Some("project"));
    assert_eq!(rule["enabled"].as_bool(), Some(false));
    assert!(rule.get("with").is_none());
    assert!(!String::from_utf8_lossy(&shim).contains("--target"));
    assert!(
        f.command(&f.wrapper(), false)
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_file(f.0.join("home/log")).unwrap();
    let old = same_file::Handle::from_path(f.wrapper()).unwrap();
    authorize();
    let next = read();
    assert_ne!(next[0], user);
    assert_ne!(next[1], receipt);
    assert_eq!(old, same_file::Handle::from_path(f.wrapper()).unwrap());
    fs::write(&record, receipt).unwrap();
    let blocked = || {
        let out = proxy(&["list"]).output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("blocked"),
            "{out:?}"
        );
        assert!(
            !proxy(&["__launch", "--", "demo"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let before = [&cfg, &record].map(|p| fs::read(p).unwrap());
        for action in ["enable", "disable"] {
            let out = proxy(&[action, "demo"]).output().unwrap();
            assert!(
                !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("rebind"),
                "{out:?}"
            );
            assert_eq!([&cfg, &record].map(|p| fs::read(p).unwrap()), before);
        }
        assert!(!f.0.join("home/log").exists());
    };
    blocked();
    authorize();
    fs::remove_file(f.wrapper()).unwrap();
    blocked();
    authorize();
    assert!(
        proxy(&["enable", "demo"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = f.command(&f.wrapper(), false).output().unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("requires all values in the project"),
        "{out:?}"
    );
    assert!(!f.0.join("home/log").exists());
    fs::write(
        f.0.join("project/shine.config.toml"),
        "[env]\nTOKEN='business'",
    )
    .unwrap();
    let out = f.command(&f.wrapper(), true).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.log(), "demo business\n");
    assert!(
        proxy(&["uninstall", "demo"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!f.wrapper().exists());
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Fixture {
    fn new(binary: &Path) -> Self {
        let f = Self::create(binary);
        f.assert_outside_project();
        f
    }

    fn assert_outside_project(&self) {
        assert!(
            self.0
                .join("outside")
                .ancestors()
                .all(|dir| !dir.join("shine.config.toml").exists())
        );
    }

    fn create(binary: &Path) -> Self {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("shine-protocol-{}", uuid::Uuid::new_v4()));
        for dir in [
            "home",
            "outside",
            "project",
            "tools",
            "state ' %PATH%! 中文/bin",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        symlink(binary, root.join("tools/shine")).unwrap();
        script(
            &root.join("tools/gpg"),
            "echo gpg >> \"$HOME/log\"\nprintf decrypted",
        );
        script(&root.join("tools/other"), "echo WRONG >> \"$HOME/log\"");
        script(
            &root.join("tools/demo"),
            r#"echo "demo $CHILD" >> "$HOME/log"
printf '%s\0' "$@"
if [ "$PROBE" = status ]; then
    IFS= read -r line
    echo "$line" >&2
    exit 37
fi
if [ "$PROBE" = signal ]; then kill -TERM $$; fi"#,
        );
        let f = Self(root);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        fs::write(
            f.state().join("update-check.json"),
            format!(r#"{{"latest_version":"2.14.2","checked_at_unix_secs":{now}}}"#),
        )
        .unwrap();
        f
    }

    fn state(&self) -> PathBuf {
        self.0.join("state ' %PATH%! 中文")
    }

    fn command(&self, path: &Path, inside: bool) -> Command {
        let mut cmd = Command::new(path);
        cmd.env_clear()
            .env("HOME", self.0.join("home"))
            .env("TMPDIR", &self.0)
            .env("NO_COLOR", "1")
            .env("SHINE_CONFIG_DIR", self.0.join("decoy"))
            .env("PATH", self.0.join("tools"))
            .current_dir(self.0.join(if inside { "project" } else { "outside" }));
        cmd
    }

    fn wrapper(&self) -> PathBuf {
        self.state().join("bin/demo")
    }

    fn image(&self, new_launcher: bool, new_rule: bool, case: &str) {
        self.image_at_schema(3, new_launcher, new_rule, case);
    }

    fn image_at_schema(&self, schema: u32, new_launcher: bool, new_rule: bool, case: &str) {
        let state = self.state();
        let target = self.0.join("tools/demo");
        let root = shine_core::shell_quote::posix_single_quote(state.to_str().unwrap());
        let entry = if new_launcher {
            "__launch -- 'demo'".to_owned()
        } else {
            format!("exec --target '{}' 'demo'", target.display())
        };
        script(
            &self.wrapper(),
            &format!("# shine-env-proxy\nexec shine --config-dir {root} env proxy {entry} \"$@\""),
        );
        let recorded = if matches!(case, "mismatch" | "disabled-mismatch") {
            self.0.join("tools/other")
        } else {
            target.clone()
        };
        let source = if case == "strict" {
            "project"
        } else {
            "inherit"
        };
        let enabled = !matches!(case, "user-off" | "disabled-mismatch");
        let recorded = toml::Value::try_from(recorded).unwrap();
        let receipt = if new_rule != (case == "mixed") {
            let bytes = serde_json::to_vec(&(
                "shine.env-proxy.binding.v1",
                ID,
                &state,
                "demo",
                &target,
                "bound-v1",
                [("TOKEN", "CHILD")],
                source,
            ))
            .unwrap();
            let hash = shine_core::digest::sha256_hex(&bytes);
            format!("[entries.demo]\nformat='bound-v1'\ntarget={recorded}\nbinding='sha256:{hash}'")
        } else {
            format!("[entries]\ndemo={recorded}")
        };
        let rule = if new_rule {
            format!("grant_id='{ID}'\nmappings=['TOKEN=CHILD']\nsource='{source}'")
        } else {
            let extra = if case == "strict" {
                "\nsource='project'"
            } else {
                ""
            };
            format!("with=['TOKEN=CHILD']{extra}")
        };
        let project = match case {
            "inside" => "[env]\nTOKEN='project'",
            "project-off" => "[proxy]\ndisable=['demo']",
            "old-off" => "[[env_proxy]]\ncommand='demo'\nwith=[]\nenabled=false",
            "old-map" => "[[env_proxy]]\ncommand='demo'\nwith=['OTHER=CHILD']\nenabled=true",
            _ => "",
        };
        fs::write(self.0.join("project/shine.config.toml"), project).unwrap();
        fs::write(state.join("config.toml"), format!("schema_version={schema}\n[env]\nTOKEN_SECRET='YQ=='\nOTHER='legacy'\n[[env_proxy]]\ncommand='demo'\nenabled={enabled}\n{rule}\n")).unwrap();
        fs::write(state.join("proxy-manifest.toml"), receipt).unwrap();
        fs::write(self.0.join("home/log"), "").unwrap();
    }

    fn log(&self) -> String {
        fs::read_to_string(self.0.join("home/log")).unwrap()
    }

    fn for_migration(binary: &Path) -> Self {
        let f = Self::create(binary);
        fs::write(f.0.join("shine.workspace.toml"), "version=1\n").unwrap();
        for dir in ["project", "outside"] {
            fs::write(f.0.join(dir).join("shine.workspace.toml"), "version=2\n").unwrap();
        }
        f
    }

    fn migrate(&self, binary: &Path, inside: bool, options: &[&str]) -> std::process::Output {
        if inside {
            // The local project stops discovery even when TMPDIR is inside another project.
            assert!(self.0.join("project/shine.config.toml").is_file());
        } else {
            self.assert_outside_project();
        }
        let output = self
            .command(binary, inside)
            .arg("--config-dir")
            .arg(self.state())
            .args(["state", "migrate"])
            .args(options)
            .output()
            .unwrap();
        assert_eq!(
            fs::read_to_string(self.0.join("shine.workspace.toml")).unwrap(),
            "version=1\n"
        );
        output
    }
}

#[test]
fn f18_project_disables_require_explicit_conversion_and_complete_binding() {
    let current = Path::new(CURRENT);
    let f = Fixture::for_migration(current);
    let project = f.0.join("project/shine.config.toml");
    let user = f.state().join("config.toml");
    let convert = "--convert-project-disables";
    for bound in [false, true] {
        f.image(bound, bound, "old-off");
        let old = format!(
            "# keep\npresets_overlay_dir='PRIVATE'\nage_identity='PRIVATE'\nexternal_shell_mode='live'\n{}\n[[env_proxy]]\ncommand='other'\nwith=['A=B']\nenabled=false\n",
            fs::read_to_string(&project).unwrap()
        );
        fs::write(&project, &old).unwrap();
        let inputs = [
            user.clone(),
            f.state().join("proxy-manifest.toml"),
            f.wrapper(),
        ];
        fs::write(
            &user,
            format!(
                "last_cleared_schema_version=3\n{}",
                fs::read_to_string(&user).unwrap()
            ),
        )
        .unwrap();
        let snapshot = || inputs.each_ref().map(|p| fs::read(p).unwrap());
        let before = snapshot();
        let run = |options: &[&str]| {
            let result = f.migrate(current, true, options);
            assert!(result.status.success(), "{result:?}");
            let message = String::from_utf8(result.stdout).unwrap();
            assert!(!message.contains("PRIVATE"));
            assert_eq!(snapshot(), before);
            assert!(f.log().is_empty());
            message
        };
        for args in [&["--dry-run"][..], &[], &[convert, "--dry-run"]] {
            let message = run(args);
            assert!(
                message.contains("overlay")
                    && message.contains("link and unlink")
                    && message.contains("age identities")
                    && message.contains("proxy demo")
                    && message.contains("proxy other"),
                "{message}"
            );
            assert_eq!(fs::read_to_string(&project).unwrap(), old);
        }
        assert!(!f.state().join("proxy-lifecycle.lock").exists());
        let message = run(&[convert]);
        let new = fs::read_to_string(&project).unwrap();
        if bound {
            assert!(message.contains("proxy.disable"), "{message}");
            assert!(new.contains("# keep\npresets_overlay_dir='PRIVATE'\nage_identity='PRIVATE'\nexternal_shell_mode='live'"));
            assert!(new.contains("[[env_proxy]]\ncommand='other'\nwith=['A=B']\nenabled=false"));
            let doc: toml::Table = toml::from_str(&new).unwrap();
            assert_eq!(doc["env_proxy"].as_array().unwrap().len(), 1);
            assert_eq!(doc["proxy"]["disable"][0].as_str(), Some("demo"));
        } else {
            assert!(message.contains("rebind"), "{message}");
            assert_eq!(new, old);
        }
        run(&[convert]);
        assert_eq!(fs::read_to_string(&project).unwrap(), new);
    }
}

#[test]
fn f18_project_conflicts_do_not_hide_user_rebinding_diagnostics() {
    let current = Path::new(CURRENT);
    let f = Fixture::for_migration(current);
    let project = f.0.join("project/shine.config.toml");
    for bound in [true, false] {
        f.image(bound, bound, "old-map");
        let mapping = fs::read_to_string(&project).unwrap();
        for (text, issue) in [
            (mapping.clone(), "project mapping retained"),
            (format!("{mapping}\n{mapping}"), "ambiguous rules retained"),
        ] {
            fs::write(&project, &text).unwrap();
            for options in [&["--dry-run"][..], &["--convert-project-disables"]] {
                let out = f.migrate(current, true, options);
                assert!(out.status.success(), "{out:?}");
                let message = String::from_utf8(out.stdout).unwrap();
                assert!(
                    message.contains(&format!("proxy demo: {issue}")),
                    "{message}"
                );
                assert_eq!(message.contains("explicitly rebind"), !bound, "{message}");
                assert!(!message.contains("OTHER=CHILD"));
                assert_eq!(fs::read_to_string(&project).unwrap(), text);
                assert!(f.log().is_empty());
            }
        }
    }
}

#[test]
fn f18_ambiguous_or_unrecognized_project_rules_remain_verbatim() {
    let current = Path::new(CURRENT);
    let f = Fixture::for_migration(current);
    f.image(true, true, "old-off");
    let path = f.0.join("project/shine.config.toml");
    let disabled = "{command='demo',with=[],enabled=false}";
    for old in [
        "env_proxy=[{command='demo',with=[],enabled=true}]\n".to_owned(),
        "env_proxy=[{command='demo',with=['A=B'],enabled=false}]\n".to_owned(),
        "env_proxy=[{command='demo',with=[],enabled=false,future='PRIVATE'}]\n".to_owned(),
        format!("env_proxy=[{disabled}, {disabled}]\n"),
        format!("env_proxy=[{disabled}, {{command='Demo',with=[],enabled=false}}]\n"),
        format!("env_proxy=[{disabled}]\n[proxy]\ndisable=['demo']\n"),
        format!("env_proxy=[{disabled}] # keep attached note\n"),
    ] {
        fs::write(&path, &old).unwrap();
        let out = f.migrate(current, true, &["--convert-project-disables"]);
        assert!(out.status.success(), "{out:?}");
        let message = String::from_utf8(out.stdout).unwrap();
        assert!(
            message.contains("proxy demo") && !message.contains("PRIVATE"),
            "{message}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        assert!(f.log().is_empty());
    }
}

#[test]
fn f18_incomplete_installation_preserves_project_disables() {
    let current = Path::new(CURRENT);
    let f = Fixture::for_migration(current);
    let project = f.0.join("project/shine.config.toml");
    let manifest = f.state().join("proxy-manifest.toml");
    for case in ["pending", "missing wrapper", "missing target"] {
        f.image(true, true, "old-off");
        match case {
            "pending" => {
                let text = fs::read_to_string(&manifest).unwrap();
                let root = toml::Value::try_from(f.state()).unwrap();
                let target = toml::Value::try_from(f.0.join("tools/demo")).unwrap();
                fs::write(&manifest, format!("{text}\n[entries.other]\nformat='bound-v1'\ntarget={target}\nbinding='pending'\n[entries.other.migration]\nruntime={root}\ntarget={target}\nformat='bound'\npresent=[true]\n")).unwrap();
            }
            "missing wrapper" => fs::remove_file(f.wrapper()).unwrap(),
            _ => fs::remove_file(f.0.join("tools/demo")).unwrap(),
        }
        let before = fs::read(&project).unwrap();
        for options in [
            &["--convert-project-disables", "--dry-run"][..],
            &["--convert-project-disables"],
        ] {
            let out = f.migrate(current, true, options);
            assert!(out.status.success(), "{out:?}");
            let message = String::from_utf8(out.stdout).unwrap();
            assert!(
                message.contains("proxy demo: legacy disable retained"),
                "{message}"
            );
            assert_eq!(fs::read(&project).unwrap(), before);
            assert!(f.log().is_empty());
        }
    }
}

#[test]
#[ignore = "set SHINE_TEST_V2142 to a trusted local v2.14.2 build for configuration compatibility"]
fn f18_old_cli_reads_restored_configuration_without_launching_proxies() {
    let old = PathBuf::from(std::env::var_os("SHINE_TEST_V2142").unwrap());
    assert!(old.is_absolute());
    let f = Fixture::for_migration(&old);
    f.image_at_schema(2, false, false, "old-off");
    let paths = [
        f.wrapper(),
        f.state().join("config.toml"),
        f.state().join("proxy-manifest.toml"),
        f.0.join("project/shine.config.toml"),
    ];
    let backup = paths.each_ref().map(|p| fs::read(p).unwrap());
    let check = |compatible: bool| {
        for inside in [false, true] {
            let out = f.migrate(&old, inside, &["--dry-run"]);
            assert_eq!(out.status.success(), compatible, "{out:?}");
            if !compatible {
                assert!(
                    String::from_utf8_lossy(&out.stderr)
                        .contains("Failed to parse global config file"),
                    "{out:?}"
                );
            }
            assert!(f.log().is_empty());
        }
    };
    check(true);
    f.image(true, true, "old-off");
    let out = f.migrate(Path::new(CURRENT), true, &["--convert-project-disables"]);
    assert!(out.status.success(), "{out:?}");
    let doc: toml::Table = toml::from_str(&fs::read_to_string(&paths[3]).unwrap()).unwrap();
    assert_eq!(doc["proxy"]["disable"][0].as_str(), Some("demo"));
    check(false);
    for (path, contents) in paths.iter().zip(backup) {
        fs::write(path, contents).unwrap();
    }
    check(true);
}

#[test]
fn f01_proxy_selects_an_executable_for_the_current_user_and_rechecks_access() {
    // SAFETY: geteuid takes no arguments. Root can execute a file with other-execute set.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new(Path::new(CURRENT));
    let tools = f.0.join("tools");
    let shadow = f.0.join("outside");
    let first = shadow.join("demo");
    let real = tools.join("demo");
    script(&first, "exit 42");
    let deny = |path: &Path| fs::set_permissions(path, fs::Permissions::from_mode(0o645)).unwrap();
    deny(&first);
    let install = || {
        let mut cmd = f.command(Path::new(CURRENT), false);
        cmd.arg("--config-dir").arg(f.state()).args([
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "TOKEN=CHILD",
        ]);
        cmd
    };
    let unavailable = install().env("PATH", &shadow).output().unwrap();
    assert!(!unavailable.status.success(), "{unavailable:?}");
    for file in ["config.toml", "proxy-manifest.toml", "bin/demo"] {
        assert!(!f.state().join(file).exists(), "{file}");
    }
    fs::write(
        f.state().join("config.toml"),
        "schema_version=3\n[env]\nTOKEN_SECRET='YQ=='\n",
    )
    .unwrap();
    let path = std::env::join_paths([&shadow, &tools]).unwrap();
    let result = install()
        .env("PATH", &path)
        .arg("--expect-target")
        .arg(&real)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let run = || {
        f.command(&f.wrapper(), false)
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    assert!(run().status.success());
    assert_eq!(f.log(), "gpg\ndemo decrypted\n");
    deny(&real);
    assert!(!run().status.success());
    assert_eq!(f.log(), "gpg\ndemo decrypted\n");
}

#[test]
fn f12_proxy_list_reports_unbound_legacy_launchers_even_when_disabled() {
    let f = Fixture::new(Path::new(CURRENT));
    f.image(false, false, "outside");
    let target = f.0.join("tools/demo");
    script(
        &f.wrapper(),
        &format!(
            "# shine-env-proxy\nexec shine env proxy exec --target {} 'demo' \"$@\"",
            shine_core::shell_quote::posix_single_quote(target.to_str().unwrap())
        ),
    );
    fs::write(f.state().join("shine.env.toml"), "invalid=[").unwrap();
    let proxy = |args: &[&str]| {
        let out = f
            .command(Path::new(CURRENT), false)
            .arg("--config-dir")
            .arg(f.state())
            .args(["env", "proxy"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let saved = proxy(&["disable", "demo"]);
    let list = proxy(&["list"]);
    assert!(
        list.contains("demo: blocked") && list.contains("rebind"),
        "{list}"
    );
    assert!(
        saved.contains("Current effective state: blocked"),
        "{saved}"
    );
    let run = || {
        f.command(&f.wrapper(), false)
            .env("SHINE_CONFIG_DIR", f.state())
            .output()
            .unwrap()
    };
    assert!(!run().status.success());
    assert!(f.log().is_empty());
    proxy(&[
        "install",
        "demo",
        "--with",
        "TOKEN=CHILD",
        "--expect-target",
        target.to_str().unwrap(),
    ]);
    assert!(proxy(&["list"]).contains("demo: TOKEN=CHILD (disabled by user)"));
    assert!(run().status.success());
    assert_eq!(f.log(), "demo \n");
    proxy(&["uninstall", "demo"]);
    assert!(proxy(&["list"]).contains("No transparent"));
}

#[test]
fn f03_proxy_legacy_refusal_never_invokes_a_bound_git_wrapper() {
    let f = Fixture::new(Path::new(CURRENT));
    f.image(false, false, "outside");
    let state = f.state();
    let overlay = state.join("overlay");
    let tools = f.0.join("tools");
    fs::create_dir_all(overlay.join(".git")).unwrap();
    fs::write(overlay.join(".git/config"), "").unwrap();
    fs::write(overlay.join("shine.env.toml"), "VALUE='overlay'").unwrap();
    // A legitimate Git wrapper would decrypt its own project value if the
    // legacy launcher tried to validate this checkout just for diagnostics.
    fs::write(
        overlay.join("shine.config.toml"),
        "[env]\nKEY_SECRET='YQ=='",
    )
    .unwrap();
    script(&tools.join("git"), r#"echo "git $CHILD" >> "$HOME/log""#);
    let config = state.join("config.toml");
    let user = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("presets_overlay_git='fixture'\n{user}")).unwrap();
    let install = f
        .command(Path::new(CURRENT), false)
        .arg("--config-dir")
        .arg(&state)
        .args([
            "env",
            "proxy",
            "install",
            "git",
            "--with",
            "KEY=CHILD",
            "--source",
            "project",
        ])
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let path = std::env::join_paths([state.join("bin"), tools.clone()]).unwrap();
    let git = f
        .command(&state.join("bin/git"), false)
        .current_dir(&overlay)
        .env("PATH", &path)
        .arg("rev-parse")
        .output()
        .unwrap();
    assert!(git.status.success(), "{git:?}");
    assert_eq!(f.log(), "gpg\ngit decrypted\n");
    fs::write(f.0.join("home/log"), "").unwrap();
    let reject = |expected: &str| {
        let out = f
            .command(&f.wrapper(), false)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert_eq!(f.log(), "", "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    };
    reject("no joint authorization");
    let manifest = state.join("proxy-manifest.toml");
    let receipt = fs::read(&manifest).unwrap();
    fs::remove_file(&manifest).unwrap();
    // Without the receipt even the Git wrapper would refuse. Put the
    // logging tool first so a stray Git lookup is still observable.
    let out = f.command(&f.wrapper(), false).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("missing proxy manifest"),
        "{out:?}"
    );
    assert_eq!(f.log(), "");
    fs::write(manifest, receipt).unwrap();
    fs::remove_file(tools.join("demo")).unwrap();
    reject("no longer exists");
}

// Exercise generated launchers with a hard depth limit even if the product
// guard regresses. Neither the backend nor the final target is a real tool.
async fn tool_dependency(name: &str, source: &str, cycle: &[&str]) {
    use shine_core::plan::SnapshotDigestV1;
    use tokio::time::{Duration, timeout};
    let f = Fixture::new(Path::new(CURRENT));
    let state = f.state();
    let bin = state.join("bin");
    let tools = f.0.join("tools");
    let log = f.0.join("home/log");
    fs::remove_file(tools.join("shine")).unwrap();
    script(
        &tools.join("shine"),
        r#"echo "$7" >> "$HOME/log"
case "$8" in --version|--no-options) echo PRIVATE_DIAGNOSTIC >&2 ;; esac
if [ "$DEPTH" -ge 4 ]; then echo limit >> "$HOME/log"; exit 79; fi
export DEPTH=$((DEPTH + 1))
exec "$REAL_SHINE" "$@""#,
    );
    let mut selector = SnapshotDigestV1::builder("shine.managed-overlay.v1");
    selector.add_observation("url", "fixture").unwrap();
    let oid = "1".repeat(40);
    let record = format!("{}:{oid}", selector.finish().as_hex());
    for tool in ["gpg", "age", "git"] {
        script(
            &tools.join(tool),
            r#"case "$1" in
    --version) echo 1.3.0 ;;
    -d|--decrypt) printf decrypted ;;
    rev-parse) case "$2" in
        --show-toplevel) echo "$PWD" ;;
        --absolute-git-dir) echo "$PWD/.git" ;;
        --verify) echo "$OID" ;;
        *) exit 2 ;;
    esac ;;
    config) case "$6" in
        remote.origin.url) printf 'fixture\0' ;;
        shine.overlayBinding) printf '%s\0' "$RECORD" ;;
        *) exit 2 ;;
    esac ;;
    *) echo "target $CHILD" >> "$HOME/log"
       if [ "$NEST" = yes ] && [ -z "$1" ]; then exec gpg nested; fi ;;
esac"#,
        );
    }
    fs::create_dir(state.join("age")).unwrap();
    fs::write(state.join("age/identity.txt"), "synthetic").unwrap();
    let mut user = "schema_version=3\n".to_owned();
    if name == "git" {
        user.push_str("presets_overlay_git='fixture'\n");
        let dir = state.join("overlay");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/HEAD"), &oid).unwrap();
        fs::write(dir.join(".git/config"), "").unwrap();
        fs::write(dir.join("shine.env.toml"), "PLAIN='decrypted'").unwrap();
    }
    user.push_str("[env]\nGPG_SECRET='YQ=='\nAGE_SECRET='age:YQ=='\n");
    fs::write(state.join("config.toml"), user).unwrap();
    let proxy = |args: &[&str]| {
        let out = f
            .command(Path::new(CURRENT), false)
            .arg("--config-dir")
            .arg(&state)
            .args(["env", "proxy"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    proxy(&["install", name, "--with", &format!("{source}=CHILD")]);
    let cross = name == "gpg" && source == "AGE";
    if cross {
        proxy(&["install", "age", "--with", "GPG=CHILD"]);
    }
    let run = async |first: bool, nested: bool| {
        fs::write(&log, "").unwrap();
        let mut cmd = f.command(&bin.join(name), false);
        cmd.env("DEPTH", "0")
            .env("REAL_SHINE", CURRENT)
            .env("OID", &oid)
            .env("RECORD", &record);
        if nested {
            cmd.env("NEST", "yes");
        }
        if first {
            cmd.env("PATH", std::env::join_paths([&bin, &tools]).unwrap());
        }
        timeout(
            Duration::from_secs(10),
            tokio::process::Command::from(cmd)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap()
    };
    let plain = run(false, false).await;
    assert!(plain.status.success(), "{plain:?}");
    assert_eq!(f.log(), format!("{name}\ntarget decrypted\n"));
    let blocked = run(true, false).await;
    assert!(!blocked.status.success(), "{blocked:?}");
    assert_eq!(f.log().lines().collect::<Vec<_>>(), cycle, "{blocked:?}");
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("recursive proxy"),
        "{blocked:?}"
    );
    let path = state.join("config.toml");
    let user = fs::read_to_string(&path).unwrap();
    if name == "age" || source == "GPG" {
        // A recursive version probe must not turn GPG into the sole hybrid
        // candidate. A recursive GPG unwrap must surface the same refusal
        // even though hybrid normally suppresses backend diagnostics.
        let vector = include_str!("../cli/src/secret/hybrid-vector.txt").trim();
        let settings = if name == "age" {
            user.replace("age:YQ==", vector)
        } else {
            format!(
                "hybrid_decrypt_backend='gpg'\n{}",
                user.replacen("YQ==", vector, 1)
            )
        };
        fs::write(&path, settings).unwrap();
        let hybrid = run(true, false).await;
        assert!(!hybrid.status.success(), "{hybrid:?}");
        let error = String::from_utf8_lossy(&hybrid.stderr);
        assert!(error.contains("recursive proxy"), "{hybrid:?}");
        assert!(!error.contains("PRIVATE_DIAGNOSTIC"), "{hybrid:?}");
        assert_eq!(f.log(), format!("{name}\n{name}\n"));
    }
    if cross {
        // Break the cycle. The enabled age wrapper now needs no tool of its
        // own. Both version and decrypt can use it, and the final GPG target
        // can call its wrapper again through the original PATH.
        fs::write(&path, user.replace("GPG_SECRET", "GPG")).unwrap();
        let nested = run(true, true).await;
        assert!(nested.status.success(), "{nested:?}");
        assert_eq!(f.log(), "gpg\nage\nage\ntarget decrypted\n".repeat(2));
    }
    proxy(&["disable", name]);
    let disabled = run(true, false).await;
    assert!(disabled.status.success(), "{disabled:?}");
    assert_eq!(f.log(), format!("{name}\ntarget \n"));
}

#[tokio::test]
async fn f01_proxy_tool_git_managed_overlay() {
    tool_dependency("git", "PLAIN", &["git", "git"]).await;
}

#[tokio::test]
async fn f01_proxy_tool_gpg_decrypt() {
    tool_dependency("gpg", "GPG", &["gpg", "gpg"]).await;
}

#[tokio::test]
async fn f01_proxy_tool_age_version() {
    tool_dependency("age", "AGE", &["age", "age"]).await;
}

#[tokio::test]
async fn f01_proxy_tool_cross_dependency() {
    tool_dependency("gpg", "AGE", &["gpg", "age", "gpg"]).await;
}

fn matrix(binary: &Path, old: bool) {
    let f = Fixture::new(binary);
    if old {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let version = f.command(binary, false).arg("--version").output().unwrap();
        assert!(
            version.status.success()
                && String::from_utf8_lossy(&version.stdout)
                    .split_whitespace()
                    .any(|s| s == "2.14.2")
        );
        // Exercise the Windows protocol at the CLI boundary independently of
        // whether this host can execute the native launcher scripts.
        let encoded = STANDARD.encode(f.state().to_str().unwrap());
        for new_rule in [false, true] {
            f.image(true, new_rule, "inside");
            let out = f
                .command(binary, true)
                .args([
                    "env",
                    "proxy",
                    "__launch",
                    "--config-dir-base64",
                    &encoded,
                    "--",
                    "demo",
                    "--target",
                    "other",
                ])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("__launch"));
            assert_eq!(f.log(), "");
        }
    }
    for (new_launcher, new_rule) in [(false, false), (false, true), (true, false), (true, true)] {
        for case in [
            "outside",
            "inside",
            "strict",
            "user-off",
            "project-off",
            "old-off",
            "old-map",
            "mismatch",
            "disabled-mismatch",
            "mixed",
        ] {
            f.image(new_launcher, new_rule, case);
            let files = [
                f.wrapper(),
                f.state().join("config.toml"),
                f.state().join("proxy-manifest.toml"),
                f.0.join("project/shine.config.toml"),
            ];
            let before = files.each_ref().map(|p| fs::read(p).unwrap());
            let out = f
                .command(
                    &f.wrapper(),
                    !matches!(case, "outside" | "user-off" | "mismatch"),
                )
                .args(["--target", "other", "--", "--config-dir", "ignored"])
                .output()
                .unwrap();
            let label =
                format!("old_cli={old} new_launcher={new_launcher} new_rule={new_rule} {case}");
            // 2.14.2 ignores the new project list, source field and manifest.
            let expected = if old && !new_launcher && !new_rule {
                match case {
                    "user-off" | "old-off" | "disabled-mismatch" => "demo \n",
                    "old-map" => "demo legacy\n",
                    _ => "gpg\ndemo decrypted\n",
                }
            } else if !old && new_launcher && new_rule && case == "outside" {
                "gpg\ndemo decrypted\n"
            } else if !old && new_launcher && new_rule && case == "inside" {
                "demo project\n"
            } else if !old
                && new_launcher == new_rule
                && matches!(case, "user-off" | "project-off" | "old-off")
            {
                "demo \n"
            } else {
                ""
            };
            let log = f.log();
            eprintln!("{label}: exit={:?} calls={log:?}", out.status.code());
            assert_eq!(log, expected, "{label}: {out:?}");
            assert_eq!(
                out.status.success(),
                !expected.is_empty(),
                "{label}: {out:?}"
            );
            if expected.is_empty() {
                assert!(out.stdout.is_empty(), "{label}: {out:?}");
                let reason = String::from_utf8_lossy(&out.stderr);
                assert_eq!(
                    out.status.code(),
                    Some(if old && new_launcher { 2 } else { 1 }),
                    "{label}: {reason}"
                );
                if old && new_launcher {
                    assert!(reason.contains("__launch"), "{label}: {reason}");
                } else if old {
                    assert!(
                        reason.contains("Failed to parse global config file"),
                        "{label}: {reason}"
                    );
                } else if new_launcher && new_rule && case == "strict" {
                    assert!(
                        reason.contains("requires all values in the project"),
                        "{label}: {reason}"
                    );
                } else if case == "mixed" {
                    assert!(reason.contains("rebind"), "{label}: {reason}");
                }
            } else {
                assert_eq!(
                    out.stdout, b"--target\0other\0--\0--config-dir\0ignored\0",
                    "{label}"
                );
            }
            assert_eq!(
                files.each_ref().map(|p| fs::read(p).unwrap()),
                before,
                "{label}"
            );
            assert!(!f.0.join("decoy").exists(), "{label}");
        }
    }
}

#[test]
fn f10_proxy_launch_selects_one_scope_and_delivers_only_the_declared_aliases() {
    let f = Fixture::new(Path::new(CURRENT));
    let state = f.state();
    let project = f.0.join("project/shine.config.toml");
    let sidecar = f.0.join("project/shine.env.toml");
    let log = f.0.join("home/log");
    let target = f.0.join("tools/demo");
    script(
        &target,
        r#"printf 'demo %s %s %s %s %s\n' "$CHILD" "$COPY" "$TO" "$TOKEN" "$OTHER" >> "$HOME/log""#,
    );
    fs::write(
        state.join("config.toml"),
        "schema_version=3\n[env]\nTOKEN_SECRET='YQ=='\nURL='personal'\nOTHER='unused'\n",
    )
    .unwrap();
    let install = |source| {
        let out = f
            .command(Path::new(CURRENT), false)
            .arg("--config-dir")
            .arg(&state)
            .args([
                "env",
                "proxy",
                "install",
                "demo",
                "--with",
                "TOKEN=CHILD",
                "--with",
                "TOKEN=COPY",
                "--with",
                "URL=TO",
                "--source",
                source,
                "--expect-target",
            ])
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let run = |settings: &str, values: &str, expected: &str| {
        fs::write(&project, settings).unwrap();
        fs::write(&sidecar, values).unwrap();
        fs::write(&log, "").unwrap();
        let out = f
            .command(&f.wrapper(), true)
            .env("CHILD", "parent")
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            expected.contains("demo "),
            "{settings} {values}: {out:?}"
        );
        assert_eq!(f.log(), expected, "{settings} {values}: {out:?}");
        assert!(
            out.stdout.is_empty()
                && !String::from_utf8_lossy(&out.stderr).contains("PRIVATE_CANARY")
        );
    };
    for source in ["inherit", "project"] {
        install(source);
        run(
            "",
            "",
            if source == "inherit" {
                "gpg\ndemo decrypted decrypted personal  \n"
            } else {
                ""
            },
        );
        run("[env]\nURL='company'", "", "");
        run("", "TOKEN_SECRET='YQ=='", "");
        run("PRIVATE_CANARY=[", "", "");
        run("presets_overlay_dir='retired'", "", "");
        run(
            "presets_overlay_dir='retired'\n[env]\nURL='company'",
            "TOKEN='team'",
            "demo team team company  \n",
        );
        run(
            "[env]\nTOKEN='team'",
            "URL='company'\nTOKEN_SECRET='YQ=='",
            "gpg\ndemo decrypted decrypted company  \n",
        );
        run(
            "[env]\nTOKEN_SECRET='YQ=='",
            "URL_SECRET='PRIVATE_CANARY'",
            "",
        );
        run(
            "[proxy]\ndisable=['demo']",
            "PRIVATE_CANARY=[",
            "demo parent    \n",
        );
        run(
            "[[env_proxy]]\ncommand='demo'\nwith=['URL=CHILD']",
            "PRIVATE_CANARY=[",
            "",
        );
    }
    script(&f.0.join("tools/gpg"), r#"echo gpg >> "$HOME/log"; exit 1"#);
    run(
        "[env]\nTOKEN='fallback'\nURL='company'",
        "TOKEN_SECRET='YQ=='",
        "gpg\n",
    );
    // A pending identity review must stop even the earlier GPG value.
    script(&f.0.join("tools/age"), r#"echo age >> "$HOME/log"; exit 1"#);
    run(
        "age_identity='project-key'\n[env]\nTOKEN_SECRET='YQ=='",
        "URL_SECRET='age:YQ=='",
        "",
    );
}

#[test]
fn f12_proxy_current_cli_matrix() {
    matrix(Path::new(CURRENT), false);
}

#[test]
#[ignore = "set SHINE_TEST_V2142 to an independently trusted build of v2.14.2"]
fn f12_proxy_downgrade_matrix() {
    let binary =
        PathBuf::from(std::env::var_os("SHINE_TEST_V2142").expect("missing trusted v2.14.2"));
    assert!(binary.is_absolute());
    matrix(&binary, true);

    // Cross actual writer output with the old CLI, including the first
    // durable image after the new rule invalidates the old installation.
    let f = Fixture::new(&binary);
    f.image(false, false, "outside");
    let files = [
        f.wrapper(),
        f.state().join("proxy-manifest.toml"),
        f.state().join("config.toml"),
    ];
    let old = files.each_ref().map(|p| fs::read(p).unwrap());
    let out = f
        .command(Path::new(CURRENT), false)
        .arg("--config-dir")
        .arg(f.state())
        .args([
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "TOKEN=CHILD",
            "--source",
            "project",
            "--expect-target",
        ])
        .arg(f.0.join("tools/demo"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    for i in 0..=2 {
        let out = f.command(&f.wrapper(), false).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{i}: {out:?}"
        );
        assert_eq!(f.log(), "");
        fs::write(&files[i], &old[i]).unwrap();
    }
    assert!(
        f.command(&f.wrapper(), false)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(f.log(), "gpg\ndemo decrypted\n");
}

#[test]
fn f12_proxy_encoded_runtime_is_exclusive_and_preserves_target_options() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let f = Fixture::new(Path::new(CURRENT));
    f.image(true, true, "user-off");
    let runtime = f.state();
    let encoded = STANDARD.encode(runtime.to_str().unwrap());
    let invoke = |input: &str, explicit: bool| {
        let mut cmd = f.command(Path::new(CURRENT), false);
        if explicit {
            cmd.arg("--config-dir").arg(&runtime);
        }
        cmd.args([
            "env",
            "proxy",
            "__launch",
            "--config-dir-base64",
            input,
            "--",
            "demo",
            "--config-dir-base64",
            "other",
            "--",
        ])
        .output()
        .unwrap()
    };
    for invalid in [
        "!invalid".to_owned(),
        STANDARD.encode([0xff]),
        STANDARD.encode("../state ' %PATH%! 中文"),
        STANDARD.encode(b"/bad\0root"),
        String::new(),
    ] {
        let out = invoke(&invalid, false);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
    }
    assert!(!invoke(&encoded, true).status.success());
    assert_eq!(f.log(), "");
    let out = invoke(&encoded, false);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"--config-dir-base64\0other\0--\0");
    assert_eq!(f.log(), "demo \n");
    f.image(true, true, "outside");
    let out = invoke(&encoded, false);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"--config-dir-base64\0other\0--\0");
    assert_eq!(f.log(), "gpg\ndemo decrypted\n");
    assert!(!f.0.join("decoy").exists());
}

#[test]
fn f12_proxy_new_entry_requires_explicit_runtime_separator_and_exact_launchers() {
    let f = Fixture::new(Path::new(CURRENT));
    f.image(true, true, "outside");
    let runtime = f.state();
    let root = runtime.to_str().unwrap();
    for argv in [
        vec!["env", "proxy", "__launch", "--", "demo"],
        vec![
            "--config-dir",
            "../state ' %PATH%! 中文",
            "env",
            "proxy",
            "__launch",
            "--",
            "demo",
        ],
        vec!["--config-dir", root, "env", "proxy", "__launch", "demo"],
        vec![
            "--config-dir",
            root,
            "env",
            "proxy",
            "__launch",
            "--target",
            "other",
            "--",
            "demo",
        ],
        vec![
            "--config-dir",
            root,
            "env",
            "proxy",
            "__launch",
            "--",
            "other",
        ],
    ] {
        let out = f
            .command(Path::new(CURRENT), false)
            .env("SHINE_CONFIG_DIR", &runtime)
            .args(&argv)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{argv:?}: {out:?}"
        );
    }
    let original = fs::read(f.wrapper()).unwrap();
    for replacement in [
        None,
        Some(&b"#!/bin/sh\n# shine-env-proxy\nexec shine other\n"[..]),
        Some(&original),
    ] {
        if let Some(bytes) = replacement {
            fs::write(f.wrapper(), bytes).unwrap();
            if bytes == original {
                fs::set_permissions(f.wrapper(), fs::Permissions::from_mode(0o700)).unwrap();
            }
        } else {
            fs::remove_file(f.wrapper()).unwrap();
        }
        let out = f
            .command(Path::new(CURRENT), false)
            .args([
                "--config-dir",
                root,
                "env",
                "proxy",
                "__launch",
                "--",
                "demo",
            ])
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("launcher set"),
            "{out:?}"
        );
    }
    assert_eq!(f.log(), "");
}

#[test]
fn f12_proxy_bound_streams_and_literal_arguments() {
    let f = Fixture::new(Path::new(CURRENT));
    for (mode, log) in [
        ("user-off", "demo \ndemo \n"),
        ("outside", "gpg\ndemo decrypted\ngpg\ndemo decrypted\n"),
    ] {
        f.image(true, true, mode);
        let mut child = f
            .command(&f.wrapper(), false)
            .env("PROBE", "status")
            .args([
                "--",
                "--help",
                "",
                "a'b\"\\",
                "a\nb",
                "--target",
                "--config-dir",
                "other",
            ])
            .arg(OsStr::from_bytes(b"\xff"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"input\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(37), "{out:?}");
        assert_eq!(
            out.stdout,
            b"--\0--help\0\0a'b\"\\\0a\nb\0--target\0--config-dir\0other\0\xff\0"
        );
        assert_eq!(out.stderr, b"input\n");
        let signal = f
            .command(&f.wrapper(), false)
            .env("PROBE", "signal")
            .output()
            .unwrap();
        assert_eq!(signal.status.code(), Some(143), "{signal:?}");
        assert_eq!(f.log(), log);
    }
}
