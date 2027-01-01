use super::*;
use std::time::{Duration, Instant};

struct Projects {
    f: Fixture,
    state: PathBuf,
    sources: PathBuf,
    app: PathBuf,
    rendered: PathBuf,
    sys: PathBuf,
}

impl Projects {
    fn new(mode: &str) -> Self {
        let f = sys_output_fixture();
        let state = f.0.join("state");
        let sources = state.join("presets");
        let script = if cfg!(windows) { "tool.ps1" } else { "tool.sh" };
        let shell = sources.join("shell/tools");
        fs::create_dir_all(&shell).unwrap();
        fs::write(shell.join("shine.toml"),format!("metadata_schema_version=2\n[[files]]\nsource='{script}'\ntarget='tool'\ntransforms=['template']\n[files.permissions]\nschema_version=1\nenvironment=[{{name='TEAM',sensitivity='plain'}}]\n")).unwrap();
        fs::write(shell.join(script), "# shell @@TEAM@@\n").unwrap();
        let meta = write_app_fixture(&f, "demo", "demo", &["data"]);
        fs::write(meta,"metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nenvironment=[{name='TEAM',sensitivity='plain'}]\n[[files]]\nsource='data'\ntransforms=['template']\n").unwrap();
        fs::write(sources.join("app/demo/data"), "app @@TEAM@@").unwrap();
        for os in ["macos", "ubuntu", "arch", "windows"] {
            let dir = sources.join("sys").join(os);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("shine.toml"),"version=2\n[[items]]\nid='plain'\nlabel='Plain'\nmode='managed'\ndriver='managed-file'\npermissions={schema_version=1,environment=[{name='TEAM',sensitivity='plain'}]}\n[items.config]\nsource='managed.txt'\ntarget='~/.config/plain.txt'\ntransforms=['template']\n").unwrap();
            fs::write(dir.join("managed.txt"), "sys @@TEAM@@").unwrap();
        }
        fs::write(
            state.join("config.toml"),
            format!("schema_version=3\nexternal_shell_mode='{mode}'\n"),
        )
        .unwrap();
        for project in ["alpha", "beta"] {
            let dir = f.0.join(project);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("shine.config.toml"),format!("presets_dir='missing'\napp_default_dest_root='private'\n[env]\nTEAM='PROJECT_{project}'\n")).unwrap();
            fs::write(
                dir.join("shine.env.toml"),
                format!("TEAM='SIDECAR_{project}'\n"),
            )
            .unwrap();
        }
        let this = Self {
            app: f.0.join("home/demo/data"),
            rendered: state.join("rendered/shell/tools").join(script),
            sys: f.0.join("home/.config/plain.txt"),
            f,
            state,
            sources,
        };
        this.user("one");
        this
    }

    fn user(&self, value: &str) {
        fs::write(
            self.state.join("shine.env.toml"),
            format!("TEAM='{value}'\n"),
        )
        .unwrap();
    }

    fn in_project(&self, project: &str, mut c: Command) -> Command {
        c.env("SHINE_PRESETS", &self.sources)
            .env("NO_COLOR", "1")
            .current_dir(self.f.0.join(project));
        c
    }

    fn command(&self, project: &str, args: &[&str]) -> Command {
        let mut c = self.in_project(project, self.f.command());
        c.args(args);
        c
    }

    fn admin_probe(&self, args: &[&str]) -> Command {
        self.in_project("beta", admin_wait_command(&self.f, args))
    }

    #[track_caller]
    fn run(&self, project: &str, args: &[&str]) -> String {
        let out = self.command(project, args).output().unwrap();
        assert!(out.status.success(), "{project} {args:?}: {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            !text.contains("PROJECT_") && !text.contains("SIDECAR_"),
            "{text}"
        );
        text
    }

    fn install(&self, development: bool) {
        let mut grant = vec!["trust", "grant", "shell/tools/tool", "--yes"];
        if development {
            grant.push("--development");
        }
        self.run("alpha", &grant);
        self.run("alpha", &["install", "shell/tools/tool", "--yes"]);
        self.run("beta", &["install", "app/demo", "--yes"]);
        seed_legacy(&self.f, "plain", ".config/plain.txt");
        fs::File::create(self.state.join("sys-lifecycle.lock")).unwrap();
        self.assert_outputs("one");
    }

    fn assert_outputs(&self, value: &str) {
        assert_eq!(
            fs::read_to_string(&self.app).unwrap(),
            format!("app {value}")
        );
        assert_eq!(
            fs::read_to_string(&self.rendered).unwrap(),
            format!("# shell {value}\n")
        );
        assert_eq!(fs::read_to_string(&self.sys).unwrap(), "same bytes");
    }

    fn blocked_upgrade(&self, domain: &str, change: impl FnOnce()) -> Output {
        self.waiting_upgrade(
            domain,
            if domain == "admin" { "shell" } else { "app" },
            &["upgrade", "--yes"],
            change,
        )
    }

    fn waiting_upgrade(
        &self,
        domain: &str,
        held: &str,
        args: &[&str],
        change: impl FnOnce(),
    ) -> Output {
        if domain == "admin" {
            // The lifecycle lock covers planning too. Confirm admin contention
            // and the held domain before allowing the edit.
            return during_admin_wait(&self.f, held, &mut self.admin_probe(args), change);
        }
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .open(self.state.join(format!("{domain}-lifecycle.lock")))
            .unwrap();
        lock.try_lock().unwrap();
        let probe = fs::File::options()
            .read(true)
            .write(true)
            .open(self.state.join(format!("{held}-lifecycle.lock")))
            .unwrap();
        let mut child = self
            .command("beta", args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            match probe.try_lock() {
                Err(fs::TryLockError::WouldBlock) => break,
                Ok(()) => probe.unlock().unwrap(),
                Err(err) => panic!("{err}"),
            }
            assert!(
                child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "missing {domain} wait"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        change();
        drop(lock);
        child.wait_with_output().unwrap()
    }
}

#[cfg(unix)]
fn swapped_runtime(domain: &str, args: &[&str], alias: bool, equivalent: bool) {
    use runtime_swap::{duplicate, files};
    use std::os::unix::fs::symlink;

    let mut p = Projects::new("snapshot");
    let independent = p.f.0.join("external");
    fs::rename(&p.sources, &independent).unwrap();
    p.sources = independent;
    let a = p.f.0.join("a");
    let b = p.f.0.join("b");
    if alias {
        fs::rename(&p.state, &a).unwrap();
        symlink(&a, &p.state).unwrap();
    }
    if domain == "sys" {
        seed_legacy(&p.f, "plain", ".config/plain.txt");
    }
    if domain == "shell" {
        p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
    }
    if args[0] == "upgrade" {
        p.run("alpha", &["install", "app/demo", "--yes"]);
        fs::write(p.sources.join("app/demo/data"), "new @@TEAM@@").unwrap();
    }
    fs::File::create(p.f.0.join("tmp/shine-admin.lockfile")).unwrap();
    fs::File::create(p.state.join(format!("{domain}-lifecycle.lock"))).unwrap();
    let held = duplicate(&p.state, &b, domain);
    let before = files(&p.state);
    let home = p.f.0.join("home");
    let targets = files(&home);
    let out = p.waiting_upgrade("admin", domain, args, || {
        if alias {
            fs::remove_file(&p.state).unwrap();
            symlink(if equivalent { &a } else { &b }, &p.state).unwrap();
        } else {
            fs::rename(&p.state, &a).unwrap();
            fs::rename(&b, &p.state).unwrap();
        }
    });
    assert_eq!(out.status.success(), equivalent, "{args:?}: {out:?}");
    if equivalent {
        assert_eq!(fs::read(&p.app).unwrap(), b"app one");
        assert!(a.join("app-manifest.toml").is_file());
        assert_eq!(files(&b), before);
    } else {
        assert_stderr_contains(&out, "retry");
        assert_eq!(files(&home), targets);
        assert_eq!(files(&a), before);
        assert_eq!(files(&p.state), before);
        drop(held);
        // The duplicate intentionally omits the release cache. Keep the retry local.
        p.f.cache_stable_version("state");
        p.run("beta", args);
        let manifest = PathBuf::from(format!("{domain}-manifest.toml"));
        let saved = fs::read(p.state.join(&manifest)).unwrap();
        assert_ne!(before.get(&manifest), Some(&saved));
        match domain {
            "app" if args[0] == "upgrade" => assert_eq!(fs::read(&p.app).unwrap(), b"new one"),
            "app" => assert_eq!(fs::read(&p.app).unwrap(), b"app one"),
            "shell" => assert_eq!(fs::read(&p.rendered).unwrap(), b"# shell one\n"),
            "sys" => assert!(!p.sys.try_exists().unwrap()),
            _ => panic!("missing retry check for {args:?}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn stage46_redirected_runtime_stops_before_any_domain_write() {
    for (domain, args) in [
        ("app", &["install", "app/demo", "--yes"][..]),
        ("app", &["upgrade", "app/demo", "--yes"]),
        ("app", &["upgrade", "--yes"]),
        ("shell", &["install", "shell/tools/tool", "--yes"]),
        ("sys", &["sys", "disable", "plain", "--yes"]),
    ] {
        swapped_runtime(domain, args, true, false);
    }
}

#[cfg(unix)]
#[test]
fn stage46_replacing_runtime_at_the_same_path_stops_install() {
    swapped_runtime("app", &["install", "app/demo", "--yes"], false, false);
}

#[cfg(unix)]
#[test]
fn stage46_relinking_to_the_same_runtime_allows_install() {
    swapped_runtime("app", &["install", "app/demo", "--yes"], true, true);
}

#[cfg(unix)]
#[test]
fn stage46_shell_checks_both_held_locks_after_admin_wait() {
    for domain in ["app", "shell"] {
        let p = Projects::new("snapshot");
        let args = ["install", "shell/tools/tool", "--yes"];
        p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
        fs::File::create(p.f.0.join("tmp/shine-admin.lockfile")).unwrap();
        fs::File::create(p.state.join("shell-lifecycle.lock")).unwrap();
        let lock = p.state.join(format!("{domain}-lifecycle.lock"));
        let other = p.f.0.join("replacement");
        let held = fs::File::create(&other).unwrap();
        held.try_lock().unwrap();
        let before = runtime_swap::files(&p.state);
        let out = p.waiting_upgrade("admin", "shell", &args, || {
            fs::rename(&other, &lock).unwrap();
        });
        assert!(!out.status.success(), "{domain}: {out:?}");
        assert_stderr_contains(&out, "retry");
        assert_eq!(runtime_swap::files(&p.state), before);
        drop(held);
        p.run("beta", &args);
        assert!(p.rendered.exists());
    }
}

#[test]
fn batch_rechecks_later_domains_after_first_lock_wait() {
    let p = Projects::new("snapshot");
    p.install(false);
    p.user("two");
    let before = fs::read(p.state.join("shell-manifest.toml")).unwrap();
    let out = p.blocked_upgrade("shell", || fs::write(&p.app, "user edit").unwrap());
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(
        fs::read_to_string(&p.rendered).unwrap(),
        "# shell one\n",
        "{out:?}"
    );
    assert_eq!(
        fs::read(p.state.join("shell-manifest.toml")).unwrap(),
        before
    );
    assert_stderr_contains(&out, "revalidate the App upgrade");
    assert_eq!(fs::read(&p.app).unwrap(), b"user edit");
    assert_eq!(fs::read(&p.sys).unwrap(), b"same bytes");
}

#[test]
fn batch_waiting_on_admin_lock_observes_the_other_domains_but_ignores_projects() {
    let p = Projects::new("snapshot");
    p.install(false);
    p.user("two");
    let before = upgrade_tree_state(&p.state);
    let out = p.blocked_upgrade("admin", || fs::write(&p.app, "personal").unwrap());
    assert_failed_with(&out, "revalidate the App upgrade");

    assert_eq!(fs::read(&p.app).unwrap(), b"personal");
    assert_eq!(before, upgrade_tree_state(&p.state));
    fs::write(&p.app, "app one").unwrap();
    let out = p.blocked_upgrade("admin", || {
        fs::write(p.f.0.join("beta/shine.config.toml"), "bad=[").unwrap()
    });
    assert!(out.status.success(), "{out:?}");
    p.assert_outputs("two");
}

#[test]
fn projects_share_outputs_approvals_and_read_only_convergence() {
    for mode in ["snapshot", "live"] {
        let p = Projects::new(mode);
        p.f.cache_stable_version("state");
        p.install(mode == "live");
        let home = p.f.0.join("home");
        let snapshot = || [upgrade_tree_state(&home), upgrade_tree_state(&p.state)];
        let before = snapshot();
        let args = ["upgrade", "--verbose", "--full-plan"];
        let first = p.run("alpha", &args);
        assert_eq!(first.matches("Fingerprint").count(), 3, "{first}");
        assert!(first.contains("environment plain TEAM"), "{first}");
        assert_eq!(first, p.run("beta", &args));
        assert_eq!(
            p.run("alpha", &["app", "info", "demo"]),
            p.run("beta", &["app", "info", "demo"])
        );
        for target in ["app/demo/data", "shell/tools/tool"] {
            p.run("beta", &["update", target]);
            p.run("beta", &["upgrade", target, "--yes"]);
        }
        let sys = p.run("beta", &["sys", "list"]);
        assert!(
            sys.contains("Legacy managed-file")
                && sys.contains("shine sys disable --dry-run -- plain"),
            "{sys}"
        );
        assert_eq!(before, snapshot(), "{mode}");
        fs::write(p.f.0.join("beta/shine.env.toml"), "invalid=[").unwrap();
        assert_eq!(first, p.run("beta", &args));
        assert_eq!(before, snapshot());
        p.user("two");
        p.run("alpha", &["upgrade", "app/demo", "--yes"]);
        assert_eq!(fs::read(&p.app).unwrap(), b"app two");
        assert_eq!(fs::read(&p.sys).unwrap(), b"same bytes");

        p.run("beta", &["upgrade", "shell/tools/tool", "--yes"]);
        p.assert_outputs("two");
        p.user("three");
        p.run("beta", &["upgrade", "--yes"]);
        p.assert_outputs("three");
        let after = snapshot();
        assert_ne!(first, p.run("alpha", &args));
        assert_eq!(after, snapshot());
        // An Env permission still requires ordinary review even at equal
        // bytes. Exercise actual convergence with a static source as well.
        write_app_fixture(&p.f, "demo", "demo", &["data"]);
        p.run("alpha", &["upgrade", "app/demo", "--yes"]);
        assert_eq!(fs::read(&p.app).unwrap(), b"managed");
        for domain in ["app", "shell"] {
            fs::remove_file(p.state.join(format!("{domain}-lifecycle.lock"))).unwrap();
        }
        let converged = snapshot();
        for project in ["alpha", "beta"] {
            assert!(p.run(project, &args).contains("Nothing to upgrade."));
            assert_eq!(converged, snapshot());
        }
        for target in ["app/demo", "shell/tools"] {
            p.run("beta", &["uninstall", target, "--yes"]);
        }
        p.run("beta", &["sys", "disable", "plain", "--yes"]);
        for path in [&p.app, &p.rendered, &p.sys] {
            assert!(!path.exists(), "{path:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn manual_generator_runs_only_on_install_and_explicit_refresh() {
    use std::os::unix::fs::PermissionsExt;
    let p = Projects::new("snapshot");
    p.f.cache_stable_version("state");
    let app = p.sources.join("app/demo");
    let script = app.join("generate.sh");
    fs::write(app.join("shine.toml"),"metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nfilesystem=[{access=['execute'],base='preset',path='generate.sh'}]\nenvironment=[{name='TEAM',sensitivity='plain'}]\n[[files]]\nsource='data'\ngenerator={script='generate.sh',env=[{source='TEAM',sensitivity='plain'}],when_env='TEAM',auto=false}\n").unwrap();
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$TEAM\" >> \"$HOME/calls\"\nprintf '%s' \"$TEAM\"\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    p.run("alpha", &["trust", "grant", "app/demo", "--yes"]);
    p.run("alpha", &["install", "app/demo", "--yes"]);
    let calls = p.f.0.join("home/calls");
    assert_eq!(fs::read(&calls).unwrap(), b"one\n");
    p.user("two");
    let before = upgrade_tree_state(&p.state);
    for args in [
        &["app", "info", "demo"][..],
        &["update", "app/demo"],
        &["upgrade", "app/demo", "--yes"],
        &["upgrade", "--yes"],
    ] {
        p.run("beta", args);
        assert_eq!(fs::read(&calls).unwrap(), b"one\n");
        assert_eq!(fs::read(&p.app).unwrap(), b"one");
    }
    assert_eq!(before, upgrade_tree_state(&p.state));
    p.run("beta", &["app", "refresh", "demo", "data", "--yes"]);
    assert_eq!(fs::read(&calls).unwrap(), b"one\ntwo\n");
    assert_eq!(fs::read(&p.app).unwrap(), b"two");
}

#[test]
fn shell_command_suffix_updates_the_installed_category_across_projects() {
    let p = Projects::new("snapshot");
    let dir = p.sources.join("shell/tools");
    let script = if cfg!(windows) {
        "second.ps1"
    } else {
        "second.sh"
    };
    let meta = dir.join("shine.toml");
    let text = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        format!("{text}\n[[files]]\nsource='{script}'\ntarget='second'\n"),
    )
    .unwrap();
    fs::write(dir.join(script), "# before\n").unwrap();
    for command in ["tool", "second"] {
        p.run(
            "alpha",
            &["trust", "grant", &format!("shell/tools/{command}"), "--yes"],
        );
    }
    p.run("alpha", &["install", "shell/tools", "--yes"]);
    let other = p.state.join("installed/shell/tools").join(script);
    assert_eq!(fs::read(&other).unwrap(), b"# before\n");
    fs::write(dir.join(script), "# after\n").unwrap();
    let args = ["upgrade", "shell/tools/tool", "--yes"];
    p.run("beta", &["trust", "grant", "shell/tools/tool", "--yes"]);
    let denied = p.command("beta", &args).output().unwrap();
    assert!(!denied.status.success(), "{denied:?}");
    assert_eq!(fs::read(&other).unwrap(), b"# before\n");
    p.run("beta", &["trust", "grant", "shell/tools/second", "--yes"]);
    p.run("beta", &args);
    assert_eq!(fs::read(&other).unwrap(), b"# after\n");
    assert!(
        p.run("alpha", &["upgrade", "shell/tools"])
            .contains("Nothing to upgrade.")
    );
}

fn two_file_app_upgrade() -> Projects {
    let p = Projects::new("snapshot");
    write_app_fixture(&p.f, "demo", "demo", &["data", "second"]);
    p.run("alpha", &["install", "app/demo", "--yes"]);
    for file in ["data", "second"] {
        fs::write(p.sources.join("app/demo").join(file), "new").unwrap();
    }
    p
}

#[test]
fn uncontended_app_upgrade_does_not_signal_admin_wait() {
    let p = two_file_app_upgrade();
    let out = p.admin_probe(&["upgrade", "--yes"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!p.f.0.join("tmp/admin-waiting").try_exists().unwrap());
    assert_eq!(fs::read(&p.app).unwrap(), b"new");
    assert_eq!(fs::read(p.app.with_file_name("second")).unwrap(), b"new");
}

#[test]
fn app_upgrade_keeps_an_edit_already_present_at_review() {
    let p = two_file_app_upgrade();
    let before = app_receipts(&p.f);
    let second = p.app.with_file_name("second");
    fs::write(&second, "local edit").unwrap();
    // Run the standalone CLI with the edit visible from the start.
    p.run("beta", &["upgrade", "--yes"]);
    assert_eq!(fs::read(&p.app).unwrap(), b"new");
    assert_eq!(fs::read(second).unwrap(), b"local edit");
    let after = app_receipts(&p.f);
    assert_app_receipt_kept(&before, &after, "app/demo/second");
    assert_eq!(
        after.find_by_source("app/demo/data").unwrap().content_hash,
        shine_core::install::hash_content(b"new")
    );
    assert!(
        !p.state
            .join("app-operation-journal.toml")
            .try_exists()
            .unwrap()
    );
}

#[test]
fn first_wait_rechecks_both_app_files() {
    let p = two_file_app_upgrade();
    p.assert_pair(
        "app",
        &p.app,
        &p.app.with_file_name("second"),
        b"managed",
        b"new",
    );
}

#[test]
fn first_wait_rechecks_both_shell_outputs() {
    let p = Projects::new("snapshot");
    let dir = p.sources.join("shell/tools");
    let name = if cfg!(windows) { "z.ps1" } else { "z.sh" };
    let path = dir.join("shine.toml");
    let first = fs::read_to_string(&path).unwrap();
    let second = first
        .trim_start_matches("metadata_schema_version=2\n")
        .replace("tool", "z");
    fs::write(path, format!("{first}{second}")).unwrap();
    fs::write(dir.join(name), "# shell @@TEAM@@\n").unwrap();
    for command in ["tool", "z"] {
        p.run(
            "alpha",
            &["trust", "grant", &format!("shell/tools/{command}"), "--yes"],
        );
    }
    p.run("alpha", &["install", "shell/tools", "--yes"]);
    p.user("two");
    p.assert_pair(
        "shell",
        &p.rendered,
        &p.rendered.with_file_name(name),
        b"# shell one\n",
        b"# shell two\n",
    );
}

impl Projects {
    fn assert_pair(
        &self,
        domain: &str,
        first: &std::path::Path,
        second: &std::path::Path,
        before: &[u8],
        after: &[u8],
    ) {
        let manifest = self.state.join(format!("{domain}-manifest.toml"));
        let receipt = fs::read(&manifest).unwrap();
        let args = ["upgrade", "--yes"];
        let out = self.waiting_upgrade("admin", domain, &args, || {
            assert_eq!(fs::read(first).unwrap(), before);
            assert_eq!(fs::read(second).unwrap(), before);
            fs::write(second, "local edit").unwrap();
        });
        assert_eq!(fs::read(first).unwrap(), before, "{out:?}");
        assert_eq!(fs::read(second).unwrap(), b"local edit", "{out:?}");
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_stderr_contains(
            &out,
            match domain {
                "app" => "revalidate the App upgrade",
                "shell" => "revalidate the Shell upgrade",
                _ => unreachable!(),
            },
        );
        assert_eq!(fs::read(&manifest).unwrap(), receipt);
        let journal = self.state.join(format!("{domain}-operation-journal.toml"));
        assert!(!journal.try_exists().unwrap());
        fs::write(second, before).unwrap();
        let ok = self.waiting_upgrade("admin", domain, &args, || {
            fs::write(self.f.0.join("beta/shine.env.toml"), "broken=[").unwrap()
        });
        assert!(ok.status.success(), "{ok:?}");
        assert_eq!(fs::read(first).unwrap(), after);
        assert_eq!(fs::read(second).unwrap(), after);
        if domain == "app" {
            let updated = app_receipts(&self.f);
            for source in ["app/demo/data", "app/demo/second"] {
                assert_eq!(
                    updated.find_by_source(source).unwrap().content_hash,
                    shine_core::install::hash_content(after)
                );
            }
        } else {
            // Only the rendered values changed. The Shell sources are identical.
            assert_eq!(fs::read(&manifest).unwrap(), receipt);
        }
        assert!(!journal.try_exists().unwrap());
    }
}

#[test]
fn first_wait_targeted_shell_keeps_a_concurrent_render_edit() {
    let p = Projects::new("snapshot");
    p.install(false);
    p.user("two");
    let args = ["upgrade", "shell/tools", "--yes"];
    let receipt = fs::read(p.state.join("shell-manifest.toml")).unwrap();
    for missing in [false, true] {
        if missing {
            fs::remove_file(&p.rendered).unwrap();
        }
        let out = p.waiting_upgrade("admin", "shell", &args, || {
            fs::write(&p.rendered, "local edit").unwrap()
        });
        assert_eq!(fs::read(&p.rendered).unwrap(), b"local edit", "{out:?}");
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(
            fs::read(p.state.join("shell-manifest.toml")).unwrap(),
            receipt
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p.rendered, fs::Permissions::from_mode(0o644)).unwrap();
        let out = p.waiting_upgrade("admin", "shell", &args, || {
            fs::set_permissions(&p.rendered, fs::Permissions::from_mode(0o600)).unwrap()
        });
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(
            fs::metadata(&p.rendered).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
#[cfg(unix)]
#[test]
fn stage43_legacy_link_waits_for_snapshot_and_fresh_approval() {
    let p = Projects::new("snapshot");
    let dir = p.sources.join("shell/tools");
    fs::write(
        dir.join("shine.toml"),
        "metadata_schema_version=2\n[[files]]\nsource='tool.sh'\ntarget='tool'\n",
    )
    .unwrap();
    fs::write(dir.join("tool.sh"), "# never invoked\n").unwrap();
    p.run("alpha", &["trust", "grant", "shell/tools/tool", "--yes"]);
    let link = p.state.join("bin/tool");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(dir.join("tool.sh"), &link).unwrap();
    for file in [
        p.f.0.join("tmp/shine-admin.lockfile"),
        p.state.join("shell-lifecycle.lock"),
    ] {
        fs::File::options()
            .append(true)
            .create(true)
            .open(file)
            .unwrap();
    }
    let expected = p.state.join("installed/shell/tools/tool.sh");
    let original = dir.join("tool.sh");
    for input in [p.state.join("shine.env.toml"), original.clone()] {
        let before = fs::read(&input).unwrap();
        let result = p.blocked_upgrade("admin", || {
            fs::write(&input, "# changed during wait\n").unwrap();
        });
        assert!(!result.status.success(), "{result:?}");
        assert_eq!(fs::read_link(&link).unwrap(), original);
        assert!(!expected.exists());
        assert!(!p.state.join("shell-manifest.toml").exists());
        assert!(!p.state.join("shell-operation-journal.toml").exists());
        assert!(!p.state.join("bin/tool.shine.rollback").exists());
        assert_eq!(fs::read(&link).unwrap(), fs::read(&original).unwrap());
        fs::write(input, before).unwrap();
    }
    let mut during = None;
    let result = p.blocked_upgrade("admin", || {
        during = Some(fs::read_link(&link).unwrap());
        fs::write(p.f.0.join("beta/shine.config.toml"), "[").unwrap();
    });
    assert_eq!(during.unwrap(), original);
    assert_eq!(fs::read_link(&link).unwrap(), expected);
    assert_eq!(fs::read(&original).unwrap(), b"# never invoked\n");
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(&link).unwrap(), b"# never invoked\n");
    assert!(p.state.join("shell-manifest.toml").is_file());
}

#[cfg(unix)]
#[test]
fn stage43_ordinary_install_blocks_legacy_switch_before_shared_writes() {
    for selection in ["shell/tools", "shell/tools/a"] {
        let p = Projects::new("snapshot");
        let dir = p.sources.join("shell/tools");
        fs::write(dir.join("shine.toml"),"metadata_schema_version=2\n[[files]]\nsource='a.sh'\ntarget='a'\n[[files]]\nsource='b.sh'\ntarget='b'\n").unwrap();
        for tool in ["a", "b"] {
            fs::write(dir.join(format!("{tool}.sh")), format!("# inert {tool}\n")).unwrap();
        }
        for tool in ["a", "b"] {
            p.run(
                "alpha",
                &["trust", "grant", &format!("shell/tools/{tool}"), "--yes"],
            );
        }
        let original = dir.join("a.sh");
        let link = p.state.join("bin/a");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&original, &link).unwrap();
        let out = p
            .command("alpha", &["install", selection, "--yes"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(fs::read_link(&link).unwrap(), original);
        for missing in [
            "shell-operation-journal.toml",
            "shell-manifest.toml",
            "bin/b",
            "bin/a.shine.rollback",
            "installed/shell/tools",
            "shell/profile.sh",
        ] {
            assert!(
                p.state.join(missing).symlink_metadata().is_err(),
                "{missing}: {out:?}"
            );
        }
        assert_stderr_contains(&out, "--replace-managed");
        p.run(
            "beta",
            &["install", "shell/tools", "--replace-managed", "--yes"],
        );
        let manifest = fs::read_to_string(p.state.join("shell-manifest.toml")).unwrap();
        for tool in ["a", "b"] {
            assert_eq!(
                fs::read_link(p.state.join("bin").join(tool)).unwrap(),
                p.state.join(format!("installed/shell/tools/{tool}.sh"))
            );
            assert!(manifest.contains(&format!("command = \"{tool}\"")));
        }
        assert!(!p.state.join("shell-operation-journal.toml").exists());
        p.run("alpha", &["upgrade", "shell/tools", "--yes"]);
        p.run("alpha", &["uninstall", "shell/tools", "--yes"]);
        assert!(original.is_file());
    }
}

#[cfg(unix)]
fn legacy_switch(mode: &str) -> Projects {
    let p = Projects::new(mode);
    let dir = p.sources.join("shell/tools");
    let mut meta =
        String::from("metadata_schema_version=2\n[[files]]\nsource='a.sh'\ntarget='a'\n");
    if mode == "live" {
        meta.push_str("transforms=['template']\n");
    }
    meta.push_str("[[files]]\nsource='b.sh'\ntarget='b'\n");
    fs::write(dir.join("shine.toml"), meta).unwrap();
    fs::write(dir.join("a.sh"), "# original\n").unwrap();
    fs::write(dir.join("b.sh"), "# b\n").unwrap();
    for name in ["a", "b"] {
        let target = format!("shell/tools/{name}");
        let mut args = vec!["trust", "grant", &target, "--yes"];
        if mode == "live" {
            args.push("--development");
        }
        p.run("alpha", &args);
    }
    let link = p.state.join("bin/a");
    if mode == "snapshot" {
        p.run("alpha", &["install", "shell/tools/a", "--yes"]);
        fs::remove_file(&link).unwrap();
    }
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(dir.join("a.sh"), &link).unwrap();
    for file in [
        p.f.0.join("tmp/shine-admin.lockfile"),
        p.state.join("shell-lifecycle.lock"),
    ] {
        fs::File::options()
            .append(true)
            .create(true)
            .open(file)
            .unwrap();
    }
    p
}

#[cfg(unix)]
#[test]
fn stage43_install_blocks_live_switch_and_snapshot_receipt_drift() {
    for mode in ["snapshot", "live"] {
        let p = legacy_switch(mode);
        let manifest = p.state.join("shell-manifest.toml");
        let before = fs::read(&manifest).ok();
        let out = p
            .command("alpha", &["install", "shell/tools", "--yes"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            p.state.join("bin/b").symlink_metadata().is_err(),
            "{mode}: {out:?}"
        );
        assert_eq!(fs::read(&manifest).ok(), before);
        assert!(!p.state.join("shell-operation-journal.toml").exists());
        assert!(!p.state.join("rendered/shell/tools/a.sh").exists());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--replace-managed"));
        p.run(
            "beta",
            &["install", "shell/tools", "--replace-managed", "--yes"],
        );
        assert!(p.state.join("bin/b").exists());
        assert!(!p.state.join("shell-operation-journal.toml").exists());
    }
}

#[cfg(unix)]
#[test]
fn stage43_live_switch_and_snapshot_repair_wait_for_approval() {
    for mode in ["snapshot", "live"] {
        let p = legacy_switch(mode);
        let original = p.sources.join("shell/tools/a.sh");
        let link = p.state.join("bin/a");
        let manifest = p.state.join("shell-manifest.toml");
        let before = fs::read(&manifest).ok();
        let mut during = None;
        let out = p.blocked_upgrade("admin", || {
            during = fs::read_link(&link).ok();
            p.user("edited");
        });
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(during.as_ref(), Some(&original), "{mode}: {out:?}");
        assert_eq!(fs::read_link(&link).unwrap(), original);
        assert_eq!(fs::read(&link).unwrap(), b"# original\n");
        assert_eq!(fs::read(&manifest).ok(), before);
        assert!(!p.state.join("rendered/shell/tools/a.sh").exists());
        assert!(!p.state.join("shell-operation-journal.toml").exists());
        p.run("alpha", &["upgrade", "shell/tools", "--yes"]);
        if mode == "live" {
            assert!(
                fs::read_to_string(&link)
                    .unwrap()
                    .contains("__shell-render")
            );
            p.run("alpha", &["__shell-render", "shell/tools/a"]);
        } else {
            assert_eq!(
                fs::read_link(&link).unwrap(),
                p.state.join("installed/shell/tools/a.sh")
            );
        }
    }
}

#[cfg(unix)]
fn sibling_upgrade(changed: &str, repair: bool) -> Projects {
    let p = Projects::new("snapshot");
    let dir = p.sources.join("shell/tools");
    let metadata = |selected: &str| {
        let mut value = String::from("metadata_schema_version=2\n");
        for tool in ["a", "b"] {
            value.push_str(&format!("[[files]]\nsource='{tool}.sh'\ntarget='{tool}'\n"));
            if tool == selected {
                value.push_str("transforms=['template']\n");
            }
        }
        fs::write(dir.join("shine.toml"), value).unwrap();
    };
    let grant = || {
        for tool in ["a", "b"] {
            p.run(
                "alpha",
                &["trust", "grant", &format!("shell/tools/{tool}"), "--yes"],
            );
        }
    };
    for file in ["a.sh", "b.sh", "helper"] {
        fs::write(dir.join(file), "# original\n").unwrap();
    }
    metadata("");
    grant();
    p.run("alpha", &["install", "shell/tools", "--yes"]);
    if repair {
        let link = p.state.join("bin").join(changed);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(dir.join(format!("{changed}.sh")), &link).unwrap();
        fs::write(dir.join("helper"), "# changed\n").unwrap();
    } else {
        metadata(changed);
    }
    grant();
    p
}

#[cfg(unix)]
#[test]
fn stage43_shared_snapshot_passes_only_committed_sibling_receipts() {
    for (changed, target, repair) in [
        ("b", None, false),
        ("b", Some("shell/tools"), false),
        ("b", Some("shell/tools/b"), false),
        ("a", Some("shell/tools"), false),
        ("b", Some("shell/tools"), true),
    ] {
        let p = sibling_upgrade(changed, repair);
        let mut args = vec!["upgrade", "--yes"];
        args.extend(target);
        p.run("beta", &args);
        let tree = p.state.join("installed/shell/tools");
        let expected = if repair {
            assert_eq!(fs::read(tree.join("helper")).unwrap(), b"# changed\n");
            tree
        } else {
            p.state.join("rendered/shell/tools")
        };
        assert_eq!(
            fs::read_link(p.state.join("bin").join(changed)).unwrap(),
            expected.join(format!("{changed}.sh"))
        );
        let manifest = p.state.join("shell-manifest.toml");
        let before = fs::read(&manifest).unwrap();
        p.run("beta", &args);
        assert_eq!(fs::read(&manifest).unwrap(), before);
        assert!(!p.state.join("shell-operation-journal.toml").exists());
    }
}

#[cfg(unix)]
#[test]
fn stage43_shared_snapshot_refuses_external_receipt_changes() {
    let p = sibling_upgrade("b", false);
    let path = p.state.join("shell-manifest.toml");
    let mut m: shine_core::runtime::ShellManifest =
        toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    m.entries
        .iter_mut()
        .find(|e| e.command == "b")
        .unwrap()
        .needs_source = true;
    let modified = toml::to_string(&m).unwrap();
    let out = p.blocked_upgrade("admin", || fs::write(&path, &modified).unwrap());
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), modified);
    assert!(!p.state.join("rendered/shell/tools/b.sh").exists());
    assert!(!p.state.join("shell-operation-journal.toml").exists());
}
