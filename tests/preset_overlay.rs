//! Overlay scope and persistence through separate CLI invocations.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[path = "support/output.rs"]
mod output;
use output::{assert_failed_with, assert_stderr_contains};

struct Fixture(PathBuf);

// Keep source and trust checks independent of the live release service.
fn cache_stable_version(state: &Path) {
    fs::write(
        state.join("update-check.json"),
        serde_json::json!({
            "latest_version": "2.14.2",
            "checked_at_unix_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
        })
        .to_string(),
    )
    .unwrap();
}

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("shine-overlay-scope-{}", uuid::Uuid::new_v4()));
        for dir in [
            "state",
            "outside",
            "project/child",
            "manual",
            "remote",
            "AppData/Roaming",
            "AppData/Local",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("state/config.toml"), "schema_version = 3\n").unwrap();
        cache_stable_version(&root.join("state"));
        fs::write(root.join("gitconfig"), "").unwrap();
        fs::write(
            root.join("project/shine.config.toml"),
            "# project settings\n",
        )
        .unwrap();
        let fixture = Self(root);
        fixture.git(&["init", "-q"]);
        fixture.git(&["config", "user.name", "Fixture"]);
        fixture.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(fixture.0.join("remote/marker"), "original\n").unwrap();
        fixture.git(&["add", "marker"]);
        fixture.git(&["commit", "-qm", "fixture"]);
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(self.0.join("remote"))
            .env("GIT_CONFIG_GLOBAL", self.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn with_invalid_managed_env() -> Self {
        let f = Self::new();
        fs::write(f.0.join("remote/shine.env.toml"), "OVERLAY_VALUE = [\n").unwrap();
        f.git(&["add", "shine.env.toml"]);
        f.git(&["commit", "-qm", "invalid overlay env"]);
        let link = f.link_git(false);
        assert!(link.status.success(), "{link:?}");
        assert_eq!(
            f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
            f.git(&["rev-parse", "HEAD"])
        );
        assert!(
            f.git(&["-C", "../state/overlay", "status", "--porcelain"])
                .is_empty()
        );
        f
    }

    fn command(&self, project: bool) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_shine"));
        command
            .current_dir(
                self.0
                    .join(if project { "project/child" } else { "outside" }),
            )
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("APPDATA", self.0.join("AppData/Roaming"))
            .env("LOCALAPPDATA", self.0.join("AppData/Local"))
            .env_remove("SUDO_USER")
            .env("SHINE_CONFIG_DIR", self.0.join("state"))
            .env_remove("SHINE_PRESETS")
            .env("GIT_CONFIG_GLOBAL", self.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1");
        command
    }

    fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.0.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    fn run(&self, project: bool, args: &[&str]) -> Output {
        self.command(project).args(args).output().unwrap()
    }

    fn link_git(&self, project: bool) -> Output {
        self.command(project)
            .args(["preset", "overlay", "link", "--git"])
            .arg(self.0.join("remote"))
            .output()
            .unwrap()
    }

    fn link_manual(&self, project: bool, path: &Path) {
        let output = self
            .command(project)
            .args(["preset", "overlay", "link"])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn prepare_manual_overlay_update(&self) -> String {
        self.git(&["clone", "-q", ".", "../manual"]);
        fs::write(
            self.0.join("state/config.toml"),
            "presets_dir = '../project/child'\npresets_overlay_dir = '../manual'\n",
        )
        .unwrap();
        fs::write(self.0.join("remote/marker"), "new revision\n").unwrap();
        self.git(&["commit", "-qam", "advance upstream"]);
        self.git(&["rev-parse", "HEAD"])
    }
}

#[test]
fn manual_and_managed_pulls_report_changes_and_convergence() {
    let f = Fixture::new();
    f.git(&["clone", "-q", ".", "../manual"]);
    let link = f.link_git(false);
    assert!(link.status.success(), "{link:?}");
    let before = f.git(&["rev-parse", "--short=7", "HEAD"]);
    fs::write(f.0.join("remote/marker"), "new revision\n").unwrap();
    f.git(&["commit", "-qam", "advance upstream"]);
    let after = f.git(&["rev-parse", "--short=7", "HEAD"]);
    let stat = f.git(&["diff", "--shortstat", &before, &after]);
    let updated = format!("updated  {before} → {after}  {stat}");
    for suffix in [updated.as_str(), "up-to-date"] {
        let output = f
            .command(false)
            .env("SHINE_PRESETS", f.0.join("manual"))
            .env("NO_COLOR", "1")
            .args(["preset", "pull"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        for label in ["preset source", "overlay source"] {
            assert_eq!(
                text.matches(&format!("{label} {suffix}")).count(),
                1,
                "{text}"
            );
        }
    }
}

#[test]
fn failed_pulls_keep_git_diagnostics_and_source_specific_guidance() {
    for managed in [false, true] {
        let f = Fixture::new();
        if managed {
            let link = f.link_git(false);
            assert!(link.status.success(), "{link:?}");
        } else {
            f.prepare_manual_overlay_update();
        }
        fs::rename(f.0.join("remote"), f.0.join("offline")).unwrap();
        for verbose in [false, true] {
            let mut cmd = f.command(false);
            cmd.env("NO_COLOR", "1").env("LC_ALL", "C");
            if verbose {
                cmd.args(["update", "--pull", "--verbose"]);
            } else {
                cmd.args(["preset", "pull"]);
            }
            let output = cmd.output().unwrap();
            assert_failed_with(&output, "fatal:");
            if managed {
                assert_stderr_contains(&output, "failed to fetch managed overlay from");
                assert_stderr_contains(&output, "git fetch failed:");
            } else {
                assert_stderr_contains(&output, "Git pull failed in");
                assert_stderr_contains(&output, "Resolve the Git error");
            }
            assert_eq!(
                String::from_utf8_lossy(&output.stderr).contains(": status "),
                verbose,
                "{output:?}"
            );
        }
    }
}

#[test]
fn preset_pull_with_state_base_updates_only_the_selected_overlay_across_projects() {
    let f = Fixture::new();
    let upstream = f.0.join("project-upstream");
    f.git(&["init", "-q", "../project-upstream"]);
    fs::write(upstream.join("shine.config.toml"), "# embedded presets\n").unwrap();
    fs::write(upstream.join(".gitignore"), "/state/\n").unwrap();
    fs::write(upstream.join("notes.txt"), "original project note").unwrap();
    let commit_project = |message| {
        f.git(&["-C", "../project-upstream", "add", "."]);
        f.git(&[
            "-C",
            "../project-upstream",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            message,
        ]);
    };
    commit_project("initial project");
    f.git(&["clone", "-q", "../project-upstream", "../checkout"]);
    let project_head = || f.git(&["-C", "../checkout", "rev-parse", "HEAD"]);
    let initial = project_head();
    fs::write(upstream.join("notes.txt"), "new project note").unwrap();
    commit_project("update project note");
    assert_ne!(
        initial,
        f.git(&["-C", "../project-upstream", "rev-parse", "HEAD"])
    );

    let project = f.0.join("checkout");
    let state = project.join("state");
    fs::create_dir(&state).unwrap();
    cache_stable_version(&state);
    let run = |cwd: &Path, args: &[&str]| {
        let out = f
            .command(true)
            .current_dir(cwd)
            .env("SHINE_CONFIG_DIR", &state)
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };

    f.git(&["clone", "-q", ".", "../manual"]);
    f.git(&["clone", "-q", ".", "../checkout/state/overlay"]);
    fs::write(f.0.join("remote/marker"), "updated overlay").unwrap();
    f.git(&["commit", "-qam", "update overlay"]);
    let overlay_head = f.git(&["rev-parse", "HEAD"]);
    let pull = |overlay: Option<(&str, &str)>| {
        let mut config = String::from("schema_version = 3\n");
        if let Some((key, target)) = overlay {
            let value = toml::Value::try_from(f.0.join(target)).unwrap();
            config.push_str(&format!("{key} = {value}\n"));
        }
        fs::write(state.join("config.toml"), config).unwrap();
        let list = run(&project, &["app", "list"]);
        assert!(
            list.lines()
                .any(|line| line.contains("Preset Source") && line.contains("external")),
            "{list}"
        );
        assert!(
            f.git(&["-C", "../checkout", "status", "--porcelain"])
                .is_empty()
        );
        let output = run(&project, &["preset", "pull"]);
        assert_eq!(project_head(), initial, "{overlay:?}: {output}");
        assert_eq!(
            fs::read(project.join("notes.txt")).unwrap(),
            b"original project note"
        );
        output
    };
    assert_eq!(pull(None).trim(), "Nothing to pull.");
    for (key, source, checkout) in [
        ("presets_overlay_dir", "manual", "manual"),
        ("presets_overlay_git", "remote", "checkout/state/overlay"),
    ] {
        let dir = f.0.join(checkout);
        let head = || f.git(&["-C", dir.to_str().unwrap(), "rev-parse", "HEAD"]);
        assert_ne!(head(), overlay_head);
        pull(Some((key, source)));
        assert_eq!(head(), overlay_head);
        assert_eq!(fs::read(dir.join("marker")).unwrap(), b"updated overlay");
    }

    // A damaged project must not influence either side of the reload.
    // A clean, tracking parent must still never be selected by implication.
    let outside = f.0.join("outside");
    fs::write(outside.join("shine.config.toml"), "bad=[").unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='../../manual'\n",
    )
    .unwrap();
    fs::write(f.0.join("remote/marker"), "newer overlay").unwrap();
    f.git(&["commit", "-qam", "advance manual overlay"]);
    for args in [
        &["preset", "pull"][..],
        &["update", "--pull"],
        &["upgrade", "--pull"],
    ] {
        let output = run(&outside, args);
        assert_eq!(project_head(), initial, "{args:?}: {output}");
        assert_eq!(f.read("checkout/notes.txt"), b"original project note");
        assert_eq!(f.read("manual/marker"), b"newer overlay");
    }
}

#[test]
fn implicit_pull_skips_borrowed_git_metadata_and_still_updates_overlay() {
    let f = Fixture::new();
    f.git(&["clone", "-q", ".", "../parent"]);
    f.git(&["clone", "-q", ".", "../manual"]);
    let state = f.0.join("parent/state");
    let presets = state.join("presets");
    fs::create_dir_all(&presets).unwrap();
    fs::write(f.0.join("parent/.git/info/exclude"), "/state/\n").unwrap();
    fs::write(
        state.join("config.toml"),
        "schema_version=3\npresets_overlay_dir='../../manual'\n",
    )
    .unwrap();
    // A second copy of the tracked files makes both views clean even with a shared index.
    fs::copy(f.0.join("parent/marker"), presets.join("marker")).unwrap();
    let entry = presets.join(".git");
    fs::write(&entry, "gitdir: ../../.git\n").unwrap();
    let head = || f.git(&["-C", "../parent", "rev-parse", "HEAD"]);
    let initial = head();
    let index = f.read("parent/.git/index");
    let check = |value: &str| {
        fs::write(f.0.join("remote/marker"), value).unwrap();
        f.git(&["commit", "-qam", "advance upstream"]);
        let out = f
            .command(false)
            .env("SHINE_CONFIG_DIR", &state)
            .args(["preset", "pull"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(head(), initial, "{out:?}");
        assert_eq!(f.read("parent/.git/index"), index);
        assert!(!f.0.join("parent/.git/FETCH_HEAD").exists());
        assert_eq!(f.read("parent/marker"), b"original\n");
        assert_eq!(fs::read(presets.join("marker")).unwrap(), b"original\n");
        assert_eq!(f.read("manual/marker"), value.as_bytes());
    };
    check("gitfile");
    #[cfg(unix)]
    {
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink("../../.git", &entry).unwrap();
        check("symlink");
        fs::rename(&presets, state.join("previous")).unwrap();
        std::os::unix::fs::symlink("..", &presets).unwrap();
        check("ancestor");
    }
}

#[test]
fn implicit_pull_accepts_a_gitfile_with_a_bound_worktree() {
    let f = Fixture::new();
    f.git(&[
        "clone",
        "-q",
        "--separate-git-dir=../metadata",
        ".",
        "../state/presets",
    ]);
    f.git(&[
        "-C",
        "../state/presets",
        "config",
        "core.worktree",
        "../state/presets",
    ]);
    fs::write(f.0.join("remote/marker"), "updated").unwrap();
    f.git(&["commit", "-qam", "advance upstream"]);
    let out = f.run(false, &["preset", "pull"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.read("state/presets/marker"), b"updated");
}

#[test]
fn implicit_pull_updates_a_registered_linked_worktree_only() {
    let f = Fixture::new();
    f.git(&["clone", "-q", ".", "../parent"]);
    let branch = f.git(&["branch", "--show-current"]);
    f.git(&[
        "-C",
        "../parent",
        "worktree",
        "add",
        "-q",
        "--track",
        "-b",
        "linked",
        "../state/presets",
        &format!("origin/{branch}"),
    ]);
    let initial = f.git(&["-C", "../parent", "rev-parse", "HEAD"]);
    fs::write(f.0.join("remote/marker"), "linked update").unwrap();
    f.git(&["commit", "-qam", "advance upstream"]);
    let out = f.run(false, &["preset", "pull"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.read("state/presets/marker"), b"linked update");
    assert_eq!(f.git(&["-C", "../parent", "rev-parse", "HEAD"]), initial);
    assert_eq!(f.read("parent/marker"), b"original\n");
}

#[cfg(unix)]
#[test]
fn dot_preset_pull_does_not_update_a_trimmed_neighbor() {
    let f = Fixture::new();
    f.git(&["clone", "-q", ".", "../checkout"]);
    let cwd = f.0.join("checkout ");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("shine.config.toml"), "").unwrap();
    fs::write(f.0.join("remote/marker"), "advanced").unwrap();
    f.git(&["commit", "-qam", "advance upstream"]);
    for path in [".", "./"] {
        let out = f
            .command(false)
            .current_dir(&cwd)
            .env("SHINE_PRESETS", path)
            .args(["preset", "pull"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(f.read("checkout/marker"), b"original\n");
        assert!(!f.0.join("checkout/.git/FETCH_HEAD").exists());
    }
}

fn write_static_app(base: &Path, name: &str) {
    let app = base.join("app").join(name);
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("shine.toml"),
        "metadata_schema_version=2\ndest='~/selected'\n[[files]]\nsource='config.txt'\n",
    )
    .unwrap();
    fs::write(app.join("config.txt"), name).unwrap();
}

#[test]
fn source_priority_saved_link_beats_custom_default_but_invocation_wins() {
    let f = Fixture::new();
    for (base, name) in [
        ("manual", "saved"),
        ("state/presets", "fallback"),
        ("outside", "invocation"),
    ] {
        write_static_app(&f.0.join(base), name);
    }
    let config = f.0.join("state/config.toml");
    fs::write(&config, "schema_version=3\npresets_dir='../manual'\n").unwrap();
    fs::write(
        f.0.join("project/shine.config.toml"),
        "presets_dir='../outside'\n",
    )
    .unwrap();
    for project in [false, true] {
        let out = f.run(project, &["app", "list"]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("saved") && !text.contains("fallback"),
            "{out:?}"
        );
        let out = f
            .command(project)
            .env("SHINE_PRESETS", f.0.join("outside"))
            .args(["app", "list"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("invocation") && !text.contains("saved"),
            "{out:?}"
        );
    }
    let out = f.run(true, &["app", "install", "saved", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.read("selected/config.txt"), b"saved");
    fs::write(&config, "presets_dir='../absent'\n").unwrap();
    let out = f.run(false, &["app", "list"]);
    assert_failed_with(&out, "absent");
    assert!(!f.0.join("absent").exists());
}

#[test]
fn source_priority_default_home_uses_embedded_even_when_explicit() {
    let f = Fixture::new();
    let home = f.0.join(".shine");
    let cache = home.join("presets/app/historicalfixture");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("shine.toml"), "metadata_schema_version=2\n").unwrap();
    let check = |cmd: &mut Command| {
        let out = cmd.args(["app", "list"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success()
                && text.contains("starship")
                && !text.contains("historicalfixture"),
            "{out:?}"
        );
    };
    check(f.command(false).env_remove("SHINE_CONFIG_DIR"));
    check(f.command(false).env("SHINE_CONFIG_DIR", &home));
    check(f.command(false).args(["--config-dir", "../.shine"]));
    #[cfg(unix)]
    {
        let alias = f.0.join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        check(f.command(false).env("SHINE_CONFIG_DIR", alias));
    }
    assert_eq!(
        fs::read(cache.join("shine.toml")).unwrap(),
        b"metadata_schema_version=2\n"
    );
}

#[test]
fn source_priority_preset_pull_fast_forwards_an_external_base_in_a_repository_subdirectory() {
    let f = Fixture::new();
    let source = f.0.join("remote/presets");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("marker"), "original preset").unwrap();
    f.git(&["add", "presets"]);
    f.git(&["commit", "-qm", "add preset subtree"]);
    f.git(&["clone", "-q", ".", "../external"]);
    let head = || f.git(&["-C", "../external", "rev-parse", "HEAD"]);
    fs::write(source.join("marker"), "updated preset").unwrap();
    f.git(&["commit", "-qam", "update preset subtree"]);
    let expected = f.git(&["rev-parse", "HEAD"]);
    assert_ne!(head(), expected);
    fs::write(
        f.0.join("state/config.toml"),
        "presets_dir = '../external/presets'\n",
    )
    .unwrap();

    let out = f.command(true).args(["preset", "pull"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(head(), expected);
    assert_eq!(f.read("external/presets/marker"), b"updated preset");

    // The invocation override can also select a subdirectory over a saved source.
    fs::write(f.0.join("state/config.toml"), "presets_dir='../manual'\n").unwrap();
    fs::write(source.join("marker"), "invocation update").unwrap();
    f.git(&["commit", "-qam", "advance preset subtree"]);
    let out = f
        .command(true)
        .env("SHINE_PRESETS", f.0.join("external/presets"))
        .args(["preset", "pull"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(head(), f.git(&["rev-parse", "HEAD"]));
    assert_eq!(f.read("external/presets/marker"), b"invocation update");
}

#[test]
fn managed_overlay_clones_and_updates_with_a_relative_state_directory() {
    for use_flag in [false, true] {
        let f = Fixture::new();
        let remote = toml::Value::try_from(f.0.join("remote")).unwrap();
        fs::write(
            f.0.join("state/config.toml"),
            format!("schema_version = 3\npresets_overlay_git = {remote}\n"),
        )
        .unwrap();
        let pull = |expected_head: &str, expected_marker: &str| {
            let mut cmd = f.command(false);
            cmd.current_dir(&f.0);
            if use_flag {
                cmd.env_remove("SHINE_CONFIG_DIR")
                    .args(["--config-dir", "state"]);
            } else {
                cmd.env("SHINE_CONFIG_DIR", "state");
            }
            let out = cmd.args(["preset", "pull"]).output().unwrap();
            assert!(out.status.success(), "use_flag={use_flag}: {out:?}");
            assert_eq!(
                f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
                expected_head
            );
            assert_eq!(
                fs::read_to_string(f.0.join("state/overlay/marker"))
                    .unwrap()
                    .trim_end(),
                expected_marker
            );
            assert!(!f.0.join("state/state").try_exists().unwrap());
            assert!(
                !f.0.join("state/overlay.shine-clone-tmp")
                    .try_exists()
                    .unwrap()
            );
        };

        assert!(!f.0.join("state/overlay").try_exists().unwrap());
        let initial = f.git(&["rev-parse", "HEAD"]);
        pull(&initial, "original");
        fs::write(f.0.join("remote/marker"), "updated").unwrap();
        f.git(&["commit", "-qam", "update overlay marker"]);
        let updated = f.git(&["rev-parse", "HEAD"]);
        assert_ne!(initial, updated);
        pull(&updated, "updated");
    }
}

#[test]
fn relative_git_overlay_source_stays_bound_to_the_link_directory() {
    let f = Fixture::new();
    let caller = f.0.join("work/link");
    fs::create_dir_all(&caller).unwrap();
    let source = f.0.join("work/source");
    f.git(&["clone", "-q", ".", "../work/source"]);
    let initial = f.git(&["-C", "../work/source", "rev-parse", "HEAD"]);
    // From work/link/, ../source is A. From state/overlay/, it is B.
    let link = f
        .command(false)
        .current_dir(&caller)
        .args(["preset", "overlay", "link", "--git", "../source"])
        .output()
        .unwrap();
    assert!(link.status.success(), "{link:?}");
    let config: toml::Table =
        toml::from_str(&fs::read_to_string(f.0.join("state/config.toml")).unwrap()).unwrap();
    let saved = Path::new(config["presets_overlay_git"].as_str().unwrap());
    assert!(saved.is_absolute(), "{saved:?}");
    assert_eq!(
        fs::canonicalize(saved).unwrap(),
        fs::canonicalize(&source).unwrap()
    );
    assert_eq!(
        f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
        initial
    );

    fs::write(source.join("marker"), "update from A\n").unwrap();
    f.git(&[
        "-C",
        "../work/source",
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qam",
        "advance A",
    ]);
    let expected = f.git(&["-C", "../work/source", "rev-parse", "HEAD"]);
    f.git(&["commit", "--allow-empty", "-qm", "decoy revision B"]);
    f.git(&["clone", "-q", ".", "../state/source"]);
    let other = f.git(&["-C", "../state/source", "rev-parse", "HEAD"]);
    assert_ne!(expected, other);

    let pull = f.run(false, &["preset", "pull"]);
    assert!(pull.status.success(), "{pull:?}");
    let actual = f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]);
    assert_eq!(actual, expected);
    assert_ne!(actual, other);
}

#[test]
fn user_overlay_link_and_unlink_ignore_legacy_project_settings() {
    let f = Fixture::new();
    let a = f.0.join("overlay-a");
    let b = f.0.join("overlay-b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let project_file = f.0.join("project/shine.config.toml");
    let saved =
        |path: &Path| toml::from_str::<toml::Table>(&fs::read_to_string(path).unwrap()).unwrap();
    let assert_project_info = |name: &str| {
        let info = f.run(true, &["preset", "overlay", "info"]);
        assert!(info.status.success(), "{info:?}");
        assert!(
            String::from_utf8_lossy(&info.stdout).contains(name),
            "{info:?}"
        );
    };
    f.link_manual(false, &a);
    assert!(!saved(&project_file).contains_key("presets_overlay_dir"));
    assert_project_info("overlay-a");
    fs::write(&project_file, "presets_overlay_dir = '../manual'").unwrap();
    f.link_manual(true, &a);
    assert_eq!(
        Path::new(
            saved(&f.0.join("state/config.toml"))["presets_overlay_dir"]
                .as_str()
                .unwrap()
        ),
        fs::canonicalize(&a).unwrap()
    );

    f.link_manual(false, &b);
    let global_file = f.0.join("state/config.toml");
    assert_eq!(
        Path::new(saved(&global_file)["presets_overlay_dir"].as_str().unwrap()),
        fs::canonicalize(&b).unwrap()
    );
    assert_project_info("overlay-b");
    let unlink = f.run(true, &["preset", "overlay", "unlink"]);
    assert!(unlink.status.success(), "{unlink:?}");
    assert_eq!(
        fs::read_to_string(project_file).unwrap(),
        "presets_overlay_dir = '../manual'"
    );
    assert_project_info("No presets overlay");
    assert!(!saved(&global_file).contains_key("presets_overlay_dir"));
}

#[test]
fn relinking_explicit_user_overlay_preserves_bytes_and_mtime() {
    use std::time::{Duration, UNIX_EPOCH};

    let f = Fixture::new();
    let project_file = f.0.join("state/config.toml");
    let contents = b"# Keep this relative spelling.\npresets_overlay_dir = '../manual' # local\n";
    fs::write(&project_file, contents).unwrap();
    fs::File::options()
        .write(true)
        .open(&project_file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(946_684_800))
        .unwrap();
    let mtime = fs::metadata(&project_file).unwrap().modified().unwrap();
    f.link_manual(true, &f.0.join("manual"));
    assert_eq!(fs::read(&project_file).unwrap(), contents);
    assert_eq!(
        fs::metadata(project_file).unwrap().modified().unwrap(),
        mtime
    );
}

fn trace_top_level_git(command: &mut Command, trace: &Path) -> (Output, Vec<serde_json::Value>) {
    let out = command
        .env_remove("GIT_TRACE2_PARENT_SID")
        .env("GIT_TRACE2_EVENT", trace)
        .output()
        .unwrap();
    let events = fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|e| !e["sid"].as_str().unwrap().contains('/'))
        .collect();
    (out, events)
}

#[test]
fn converged_upgrade_checks_managed_overlay_before_and_after_one_runtime_capture() {
    let f = Fixture::new();
    assert!(f.link_git(false).status.success());
    let traced_upgrade = |trace: &Path, args: &[&str]| {
        let (out, events) = trace_top_level_git(f.command(false).arg("upgrade").args(args), trace);
        let calls: Vec<_> = events
            .iter()
            .filter(|e| e["event"] == "start")
            .map(|e| e["argv"][1].as_str().unwrap().to_owned())
            .collect();
        (out, calls)
    };
    let check = ["rev-parse", "config", "rev-parse"];
    let assert_converged = |trace: &str, args: &[&str]| {
        let (out, calls) = traced_upgrade(&f.0.join(trace), args);
        assert!(
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).contains("Nothing to upgrade."),
            "{args:?}: {out:?}"
        );
        assert_eq!(calls, check.repeat(2), "{args:?}");
    };
    assert_converged("all.jsonl", &[]);
    let invalid = f.0.join("invalid.jsonl");
    fs::write(&invalid, "").unwrap();
    for target in ["sys/", "sys/ ", "sys/bad.id", "sys/å"] {
        let (out, calls) = traced_upgrade(&invalid, &[target, "--pull"]);
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("invalid system target"),
            "{target}: {out:?}"
        );
        assert!(calls.is_empty(), "{target}: {calls:?}");
    }
    let (out, calls) = traced_upgrade(&invalid, &["shell/tools", "--prune-stale", "--pull"]);
    assert_failed_with(&out, "`--prune-stale` applies only to app targets");
    assert!(calls.is_empty(), "{calls:?}");
    // A missing item reaches both preflight and formal review. Parsing its
    // selector must not capture a third runtime.
    let (out, calls) = traced_upgrade(&f.0.join("sys.jsonl"), &["sys/Missing-1_item"]);
    assert_failed_with(&out, "unknown sys item");
    assert_eq!(calls, check.repeat(4));

    write_static_app(&f.0.join("state/overlay"), "demo");
    assert_converged("target.jsonl", &["app/demo", "--skip-admin"]);

    // An absent implicit base is allowed. Git's first trace write turns it into
    // a regular file, so capture must fail between the two source checks.
    let base = f.0.join("state/presets");
    if base.exists() {
        fs::remove_dir(&base).unwrap();
    }
    let (out, calls) = traced_upgrade(&base, &[]);
    assert!(
        !out.status.success()
            && !String::from_utf8_lossy(&out.stdout).contains("Nothing to upgrade."),
        "{out:?}"
    );
    assert_eq!(calls, check);
}

#[test]
fn localized_pull_skips_plain_base_and_updates_git_overlay() {
    let f = Fixture::new();
    let expected = f.prepare_manual_overlay_update();
    let trace = f.0.join("git-trace.jsonl");
    let locale = "zh_CN.UTF-8";
    let (output, events) = trace_top_level_git(
        f.command(true)
            .env("LC_ALL", locale)
            .env("LANGUAGE", "zh_CN")
            .env("GIT_TRACE2_ENV_VARS", "LC_ALL")
            .args(["preset", "pull"]),
        &trace,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(f.git(&["-C", "../manual", "rev-parse", "HEAD"]), expected);

    // Real Git records its incoming environment even when it has no Chinese catalog.
    let mut saw_probe = false;
    let mut saw_pull = false;
    for start in events.iter().filter(|e| e["event"] == "start") {
        let args = &start["argv"].as_array().unwrap()[1..];
        let probe = args == ["rev-parse", "--show-toplevel"];
        saw_probe |= probe;
        saw_pull |= args == ["pull", "--ff-only"];
        let expected_locale = if probe { "C" } else { locale };
        assert!(
            events.iter().any(|e| e["sid"] == start["sid"]
                && e["event"] == "def_param"
                && e["param"] == "LC_ALL"
                && e["value"] == expected_locale),
            "{args:?} expected {expected_locale}"
        );
    }
    assert!(saw_probe && saw_pull);
}

#[test]
fn repository_probe_error_stops_pull_before_overlay_sync() {
    let f = Fixture::new();
    let upstream = f.prepare_manual_overlay_update();
    let original = f.git(&["-C", "../manual", "rev-parse", "HEAD"]);
    assert_ne!(original, upstream);
    // Git includes the path in its error. Text in the path must not classify the failure.
    let base = f.0.join("not a git repository");
    fs::create_dir(&base).unwrap();
    fs::write(base.join(".git"), "invalid gitfile\n").unwrap();
    let output = f
        .command(true)
        .env("SHINE_PRESETS", &base)
        .env("LC_ALL", "zh_CN.UTF-8")
        .env("LANGUAGE", "zh_CN")
        .args(["preset", "pull"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert_stderr_contains(&output, "invalid gitfile format");
    assert_eq!(f.git(&["-C", "../manual", "rev-parse", "HEAD"]), original);
    assert!(!f.0.join("manual/.git/FETCH_HEAD").exists());
}

#[test]
fn upgrade_pull_reloads_the_repaired_user_overlay_even_under_a_broken_project() {
    let f = Fixture::with_invalid_managed_env();
    fs::write(f.0.join("project/shine.config.toml"), "bad=[").unwrap();
    fs::write(f.0.join("remote/shine.env.toml"), "VALUE='repaired'\n").unwrap();
    f.git(&["commit", "-qam", "repair"]);
    let output = f.run(true, &["upgrade", "--pull", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        f.read("state/overlay/shine.env.toml"),
        b"VALUE='repaired'\n"
    );
    fs::write(
        f.0.join("remote/shine.env.toml"),
        "VALUE=['PRIVATE_CANARY'\n",
    )
    .unwrap();
    f.git(&["commit", "-qam", "break"]);
    let output = f.run(true, &["upgrade", "--pull", "--yes"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("shine.env.toml") && !stderr.contains("PRIVATE_CANARY"),
        "{output:?}"
    );
}

#[test]
fn pull_recovers_invalid_managed_env_from_upstream() {
    let f = Fixture::with_invalid_managed_env();
    fs::write(
        f.0.join("remote/shine.env.toml"),
        "OVERLAY_VALUE = 'repaired'\n",
    )
    .unwrap();
    f.git(&["commit", "-qam", "repair overlay env"]);
    let repaired = f.git(&["rev-parse", "HEAD"]);
    let pull = f.run(true, &["preset", "pull"]);
    assert!(pull.status.success(), "{pull:?}");
    assert_eq!(
        f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
        repaired
    );
    let value = f.run(true, &["env", "get", "OVERLAY_VALUE"]);
    assert!(value.status.success(), "{value:?}");
    assert_eq!(value.stdout, b"repaired\n");
}

#[test]
fn unlink_recovers_invalid_managed_env_without_changing_checkout() {
    let f = Fixture::with_invalid_managed_env();
    let original = f.read("state/overlay/shine.env.toml");
    let head = f.git(&["rev-parse", "HEAD"]);
    let unlink = f.run(false, &["preset", "overlay", "unlink"]);
    assert!(unlink.status.success(), "{unlink:?}");
    let config: toml::Table =
        toml::from_str(&fs::read_to_string(f.0.join("state/config.toml")).unwrap()).unwrap();
    assert!(!config.contains_key("presets_overlay_git"));
    let info = f.run(false, &["preset", "overlay", "info"]);
    assert!(info.status.success(), "{info:?}");
    assert!(String::from_utf8_lossy(&info.stdout).contains("No presets overlay is configured"));
    assert_eq!(f.read("state/overlay/shine.env.toml"), original);
    assert_eq!(
        f.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
        head
    );
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn git_overlay_link_from_broken_project_initializes_only_the_user_source() {
    let fixture = Fixture::new();
    fs::remove_dir_all(fixture.0.join("state")).unwrap();
    fs::write(fixture.0.join("project/shine.config.toml"), "broken=[").unwrap();
    let output = fixture.link_git(true);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.read("state/overlay/marker"), b"original\n");
    assert_eq!(fixture.read("project/shine.config.toml"), b"broken=[");
}

#[test]
fn failed_git_overlay_rebind_preserves_existing_checkout_and_config() {
    let fixture = Fixture::new();
    assert!(fixture.link_git(false).status.success());
    fs::write(fixture.0.join("state/overlay/local-edit"), "retain\n").unwrap();
    let global = fixture.read("state/config.toml");
    let project = fixture.read("project/shine.config.toml");
    for cwd in [false, true] {
        let output = fixture
            .command(cwd)
            .args(["preset", "overlay", "link", "--git"])
            .arg(fixture.0.join("manual"))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("managed overlay switch failed"));
        assert_eq!(fixture.read("state/config.toml"), global);
        assert_eq!(fixture.read("project/shine.config.toml"), project);
        assert_eq!(fixture.read("state/overlay/local-edit"), b"retain\n");
    }
    // A statically invalid lock must stop the rebind before staging a clone.
    fixture.git(&["clone", "-q", ".", "../manual"]);
    let lock = fixture.0.join("state/config-write.lock");
    fs::rename(&lock, fixture.0.join("old-lock")).unwrap();
    fs::create_dir(&lock).unwrap();
    let entries = || {
        fs::read_dir(fixture.0.join("state"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = entries();
    let output = fixture
        .command(false)
        .args(["preset", "overlay", "link", "--git"])
        .arg(fixture.0.join("manual"))
        .output()
        .unwrap();
    assert_failed_with(&output, "lock");
    assert_eq!(entries(), before, "left a staged clone");
    assert_eq!(fixture.read("state/config.toml"), global);
    assert_eq!(fixture.read("state/overlay/local-edit"), b"retain\n");
    assert_eq!(
        fixture.git(&["-C", "../state/overlay", "rev-parse", "HEAD"]),
        fixture.git(&["rev-parse", "HEAD"])
    );
}

#[test]
fn f16_bad_link_lock_stops_before_directory_creation() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("state/config-write.lock")).unwrap();
    let before = f.read("state/config.toml");
    for args in [
        &["preset", "link", "new", "--create"][..],
        &["preset", "overlay", "link", "new", "--create"],
    ] {
        let out = f.run(false, args);
        assert_failed_with(&out, "lock");
        assert!(!f.0.join("outside/new").exists(), "{args:?}");
        assert_eq!(f.read("state/config.toml"), before);
    }
}

#[test]
fn f16_bad_link_lock_stops_before_refreshing_a_matching_mirror() {
    let f = Fixture::new();
    assert!(f.link_git(false).status.success());
    let lock = f.0.join("state/config-write.lock");
    fs::rename(&lock, f.0.join("original-lock")).unwrap();
    fs::create_dir(&lock).unwrap();
    fs::write(f.0.join("remote/marker"), "different").unwrap();
    f.git(&["commit", "-qam", "changed"]);
    let out = f.link_git(false);
    assert_failed_with(&out, "lock");
    assert_eq!(f.read("state/overlay/marker"), b"original\n");
}

#[test]
fn project_pull_ignores_shadowing_and_clones_the_user_overlay() {
    let fixture = Fixture::new();
    fixture.git(&["clone", "-q", ".", "../manual"]);
    fs::write(fixture.0.join("remote/marker"), "new revision\n").unwrap();
    fixture.git(&["commit", "-qam", "advance upstream"]);
    let project_config = fixture.0.join("project/shine.config.toml");
    let remote = fixture.0.join("remote");
    fs::write(
        fixture.0.join("state/config.toml"),
        format!(
            "schema_version = 3\npresets_overlay_git = {}\n",
            toml::Value::String(remote.to_str().unwrap().to_owned())
        ),
    )
    .unwrap();
    fs::write(
        &project_config,
        "presets_dir = 'child'\npresets_overlay_dir = '../manual'\n",
    )
    .unwrap();
    let pull = || {
        let output = fixture.run(true, &["preset", "pull"]);
        assert!(output.status.success(), "{output:?}");
    };
    pull();
    assert_eq!(fixture.read("manual/marker"), b"original\n");
    assert_eq!(fixture.read("state/overlay/marker"), b"new revision\n");

    fs::write(project_config, "presets_dir = 'child'\n").unwrap();
    pull();
    assert_eq!(fixture.read("state/overlay/marker"), b"new revision\n");
}

#[test]
fn global_git_overlay_survives_reload_and_pull_and_project_manual_link_still_works() {
    let fixture = Fixture::new();
    let output = fixture.link_git(false);
    assert!(output.status.success(), "{output:?}");
    for project in [false, true] {
        let output = fixture.run(project, &["preset", "overlay", "info"]);
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("Overlay Git source:"),
            "{output:?}"
        );
    }
    fs::write(fixture.0.join("remote/marker"), "updated\n").unwrap();
    fixture.git(&["commit", "-qam", "update"]);
    let output = fixture.run(false, &["preset", "pull"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.read("state/overlay/marker"), b"updated\n");

    let project_config = fixture.read("project/shine.config.toml");
    let output = fixture
        .command(true)
        .args(["preset", "overlay", "link"])
        .arg(fixture.0.join("manual"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let saved: toml::Table =
        toml::from_str(&fs::read_to_string(fixture.0.join("state/config.toml")).unwrap()).unwrap();
    assert!(saved.contains_key("presets_overlay_dir"));
    assert!(!saved.contains_key("presets_overlay_git"));
    let global = fixture.read("state/config.toml");

    fs::write(
        fixture.0.join("manual/shine.env.toml"),
        "OVERLAY_SOURCE = 'project-local'\n",
    )
    .unwrap();
    let info = fixture.run(true, &["preset", "overlay", "info"]);
    assert_eq!(info.status.code(), Some(0), "{info:?}");
    assert!(info.stderr.is_empty(), "{info:?}");
    let stdout = String::from_utf8_lossy(&info.stdout);
    assert!(stdout.contains("manual"), "{info:?}");
    assert!(stdout.contains("Active"), "{info:?}");
    assert!(!stdout.contains("Overlay Git source:"), "{info:?}");
    let value = fixture.run(true, &["env", "get", "OVERLAY_SOURCE"]);
    assert_eq!(value.status.code(), Some(0), "{value:?}");
    assert_eq!(value.stdout, b"project-local\n");
    assert!(value.stderr.is_empty(), "{value:?}");
    assert_eq!(fixture.read("project/shine.config.toml"), project_config);
    assert_eq!(fixture.read("state/config.toml"), global);
    assert_eq!(fixture.read("state/overlay/marker"), b"updated\n");
}

fn write_shell_source(root: &Path, category: &str, contents: &str) {
    let dir = root.join("shell").join(category);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("shine.toml"), "[[files]]\nsource = 'example.ts'\ntarget = 'example'\nruntime = 'bun'\n[files.permissions]\nschema_version = 1\n").unwrap();
    fs::write(dir.join("example.ts"), contents).unwrap();
}

#[test]
fn historical_implicit_code_needs_an_explicit_source_even_with_saved_trust() {
    let f = Fixture::new();
    let root = f.0.join("state/presets");
    write_shell_source(&root, "utils", "throw new Error('fixture');");
    let app = root.join("app/starship");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("shine.toml"), "metadata_schema_version=2\ndest='~/.config/demo'\npost_install={command='never-executed',args=[]}\n[[files]]\nsource='config.txt'\n").unwrap();
    fs::write(app.join("config.txt"), "fixture").unwrap();
    for target in ["shell/utils/example", "app/starship"] {
        let grant = ["trust", "grant", target, "--development", "--yes"];
        let output = f
            .command(false)
            .env("SHINE_PRESETS", &root)
            .args(grant)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let before = f.read("state/trust.toml");
        for args in [&grant[..], &["install", target, "--yes"]] {
            let rejected = f.run(false, args);
            assert_failed_with(&rejected, "SHINE_PRESETS");
        }
        assert_eq!(before, f.read("state/trust.toml"));
    }
    assert!(!f.0.join("state/shell-manifest.toml").exists());
    assert!(!f.0.join("state/app-manifest.toml").exists());
}

#[test]
fn managed_git_development_trust_follows_source_and_branch_not_checkout_path() {
    let f = Fixture::new();
    write_shell_source(&f.0.join("remote"), "demo", "first");
    f.git(&["add", "shell"]);
    f.git(&["commit", "-qm", "add command"]);
    let linked = f.link_git(false);
    assert!(linked.status.success(), "{linked:?}");
    let grant = || {
        let out = f.run(
            false,
            &[
                "trust",
                "grant",
                "shell/demo/example",
                "--development",
                "--yes",
            ],
        );
        assert!(out.status.success(), "{out:?}");
    };
    let inspect = |status: &str| {
        let out = f.run(false, &["trust", "inspect", "shell/demo/example"]);
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains(status),
            "{out:?}"
        );
    };
    grant();
    write_shell_source(&f.0.join("remote"), "demo", "edited");
    f.git(&["commit", "-qam", "normal edit"]);
    assert!(f.run(true, &["preset", "pull"]).status.success());
    inspect("development trusted");
    f.git(&["branch", "selected"]);
    let selected = f
        .command(false)
        .args(["preset", "overlay", "link", "--git"])
        .arg(f.0.join("remote"))
        .args(["--branch", "selected"])
        .output()
        .unwrap();
    assert!(selected.status.success(), "{selected:?}");
    inspect("source changed");
    grant();
    f.git(&["clone", "-q", ".", "../manual"]);
    let switched = f
        .command(false)
        .args(["preset", "overlay", "link", "--git"])
        .arg(f.0.join("manual"))
        .output()
        .unwrap();
    assert!(switched.status.success(), "{switched:?}");
    inspect("source changed");
    grant();
    let saved = f.read("state/trust.toml");
    f.git(&[
        "-C",
        "../state/overlay",
        "remote",
        "set-url",
        "origin",
        f.0.join("remote").to_str().unwrap(),
    ]);
    let mismatch = f.run(false, &["trust", "inspect", "shell/demo/example"]);
    assert!(!mismatch.status.success(), "{mismatch:?}");
    assert_eq!(saved, f.read("state/trust.toml"));
}

#[test]
fn rebind_manual_config_mismatch_cannot_reuse_the_old_checkout_after_failed_pull() {
    let f = Fixture::new();
    write_shell_source(&f.0.join("remote"), "demo", "first");
    fs::write(
        f.0.join("remote/shine.env.toml"),
        "FROM_MIRROR='previous'\n",
    )
    .unwrap();
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "first"]);
    assert!(f.link_git(false).status.success());
    let grant = [
        "trust",
        "grant",
        "shell/demo/example",
        "--development",
        "--yes",
    ];
    assert!(f.run(false, &grant).status.success());
    let before = f.read("state/trust.toml");
    let config = f.0.join("state/config.toml");
    fs::write(
        &config,
        format!(
            "presets_overlay_git={}\n",
            toml::Value::try_from(f.0.join("missing")).unwrap()
        ),
    )
    .unwrap();
    assert!(!f.run(false, &["preset", "pull"]).status.success());
    assert_eq!(f.read("state/overlay/shell/demo/example.ts"), b"first");
    for args in [&grant[..], &["env", "get", "FROM_MIRROR"]] {
        let out = f.run(false, args);
        assert_failed_with(&out, "does not match");
    }
    assert_eq!(before, f.read("state/trust.toml"));
    assert!(
        f.run(false, &["trust", "revoke", "shell/demo/example"])
            .status
            .success()
    );
}

#[test]
fn rebind_protects_direct_launchers_but_allows_installed_snapshots() {
    let f = Fixture::new();
    assert!(f.link_git(false).status.success());
    f.git(&["clone", "-q", ".", "../manual"]);
    let switch = || {
        f.command(false)
            .args(["preset", "overlay", "link", "--git"])
            .arg(f.0.join("manual"))
            .output()
            .unwrap()
    };
    let state = f.0.join("state");
    let manifest = state.join("shell-manifest.toml");
    let seed = |source: PathBuf| {
        let entry = serde_json::json!({"category":"demo","command":"run","mode":"snapshot","runtime":"native","source_path":source,
            "rendered_path":state.join("rendered/shell/demo/run.sh"),"content_hash":1});
        fs::write(
            &manifest,
            toml::to_string(&serde_json::json!({"schema_version":2,"entries":[entry]})).unwrap(),
        )
        .unwrap();
    };
    seed(state.join("overlay/marker"));
    let rejected = switch();
    assert_failed_with(&rejected, "installed Shell command");
    let file = state.join("installed/shell/demo/run.sh");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"existing").unwrap();
    seed(file.clone());
    let changed = switch();
    assert!(changed.status.success(), "{changed:?}");
    assert_eq!(fs::read(file).unwrap(), b"existing");
}

#[test]
fn historical_implicit_custom_code_has_independent_grants() {
    let f = Fixture::new();
    let root = f.0.join("state/presets");
    write_shell_source(&root, "retired", "example");
    // Batch inspection must not hide the unrelated custom target.
    write_shell_source(&root, "utils", "ambiguous");
    for (flag, expected) in [
        (None, "code changed"),
        (Some("--development"), "source changed"),
    ] {
        let mut args = vec!["trust", "grant", "shell/retired/example", "--yes"];
        args.extend(flag);
        let explicit = f
            .command(false)
            .env("SHINE_PRESETS", &root)
            .args(&args)
            .output()
            .unwrap();
        assert!(explicit.status.success(), "{explicit:?}");
        let inspect = f.run(false, &["trust", "inspect", "shell/retired/example"]);
        assert!(
            inspect.status.success() && String::from_utf8_lossy(&inspect.stdout).contains(expected),
            "{inspect:?}"
        );
        let enroll = f.run(false, &args);
        assert!(enroll.status.success(), "{enroll:?}");
        let list = f
            .command(false)
            .env("NO_COLOR", "1")
            .args(["trust", "list"])
            .output()
            .unwrap();
        assert!(
            list.status.success()
                && String::from_utf8_lossy(&list.stdout)
                    .lines()
                    .any(|line| line.contains("shell/retired/example") && line.contains("current")),
            "{list:?}"
        );
        let current = f.run(false, &["trust", "inspect", "shell/retired/example"]);
        assert!(
            current.status.success()
                && String::from_utf8_lossy(&current.stdout).contains("is trusted"),
            "{current:?}"
        );
    }
}

#[test]
fn killed_overlay_switch_restores_previous_checkout_offline_without_pulling() {
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    assert!(f.link_git(false).status.success());
    let bin = f.0.join("programs");
    fs::create_dir(&bin).unwrap();
    let demo = bin.join(format!("demo{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    fs::copy("/bin/echo", &demo).unwrap();
    #[cfg(windows)]
    fs::copy(std::env::var_os("COMSPEC").unwrap(), &demo).unwrap();
    let installed = f
        .command(false)
        .env("PATH", &bin)
        .args([
            "env",
            "proxy",
            "install",
            "demo",
            "--with",
            "VALUE",
            "--expect-target",
        ])
        .arg(&demo)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    let before = f.read("state/config.toml");
    fs::write(f.0.join("state/overlay/local-edit"), b"retain").unwrap();
    f.git(&["clone", "-q", ".", "../manual"]);
    fs::write(f.0.join("manual/marker"), b"replacement").unwrap();
    f.git(&[
        "-C",
        "../manual",
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qam",
        "change",
    ]);
    // The configuration lock now also protects journal creation. Pause the first
    // Git check of the published replacement instead, before the final save.
    let tools = f.0.join("tools");
    fs::create_dir(&tools).unwrap();
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .unwrap();
    let source = tools.join("probe.rs");
    fs::write(
        &source,
        r#"
        use std::{env, fs, path::PathBuf, process};
        fn main() {
            let state = PathBuf::from(env::var_os("SHINE_CONFIG_DIR").unwrap());
            if fs::read(state.join("overlay/marker")).is_ok_and(|b| b == b"replacement") {
                let gate = fs::File::open(state.join("gate")).unwrap();
                fs::write(state.join("published"), "").unwrap();
                gate.lock().unwrap();
                return;
            }
            let status = process::Command::new(env::var_os("SHINE_TEST_GIT").unwrap())
                .args(env::args_os().skip(1)).status().unwrap();
            process::exit(status.code().unwrap_or(1));
        }
    "#,
    )
    .unwrap();
    let build = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(tools.join(name))
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let gate = fs::File::create(f.0.join("state/gate")).unwrap();
    gate.lock().unwrap();
    let mut child = f
        .command(false)
        .env("SHINE_TEST_GIT", git)
        .env(
            "PATH",
            std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(&path)))
                .unwrap(),
        )
        .args(["preset", "overlay", "link", "--git"])
        .arg(f.0.join("manual"))
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while !f.0.join("state/published").exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "switch exited before publication"
        );
        if Instant::now() > until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("replacement was not published");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let probe = fs::File::options()
        .write(true)
        .open(f.0.join("state/config-write.lock"))
        .unwrap();
    let available = probe.try_lock();
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    drop(gate);
    available.expect("Git verification must run outside the configuration lock");
    drop(probe);
    fs::rename(f.0.join("remote"), f.0.join("offline")).unwrap();
    assert_eq!(f.read("state/config.toml"), before);
    let blocked = f.run(false, &["app", "list"]);
    assert_failed_with(&blocked, "shine preset pull");
    // Even independent CLI writers must preserve the original digest until recovery.
    let copy = bin.join(format!("shine{}", std::env::consts::EXE_SUFFIX));
    let install = || {
        f.command(false)
            .args(["self", "install", "--dest"])
            .arg(&copy)
            .output()
            .unwrap()
    };
    let disable = || f.run(false, &["env", "proxy", "disable", "demo"]);
    let launcher = f.read("state/bin/demo");
    let manifest = f.read("state/proxy-manifest.toml");
    let outcomes = [
        disable(),
        install(),
        f.run(false, &["env", "proxy", "uninstall", "demo"]),
    ];
    assert!(
        outcomes.iter().all(|out| !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("shine preset pull")),
        "{outcomes:?}"
    );
    assert_eq!(f.read("state/config.toml"), before);
    assert_eq!(f.read("state/bin/demo"), launcher);
    assert_eq!(f.read("state/proxy-manifest.toml"), manifest);
    assert!(!copy.exists() && !f.0.join("state/self-installed.json").exists());
    // A concurrent settings edit must not be silently overwritten or used for rollback.
    let changed = [before.as_slice(), b"\n# edited after interruption\n"].concat();
    fs::write(f.0.join("state/config.toml"), &changed).unwrap();
    assert!(!f.run(false, &["preset", "pull"]).status.success());
    assert_eq!(f.read("state/config.toml"), changed);
    assert_eq!(f.read("state/overlay/marker"), b"replacement");
    fs::write(f.0.join("state/config.toml"), &before).unwrap();
    let link = f
        .command(false)
        .args(["preset", "link"])
        .arg(f.0.join("manual"))
        .output()
        .unwrap();
    assert!(!link.status.success(), "{link:?}");
    assert_eq!(f.read("state/config.toml"), before);
    let active = f.0.join("state/overlay");
    let displaced = f.0.join("retained");
    fs::rename(&active, &displaced).unwrap();
    fs::create_dir(&active).unwrap();
    fs::write(active.join("unrelated"), "keep").unwrap();
    assert!(!f.run(false, &["preset", "pull"]).status.success());
    assert_eq!(f.read("state/overlay/unrelated"), b"keep");
    fs::rename(&active, f.0.join("unrelated")).unwrap();
    fs::rename(displaced, active).unwrap();
    let retry = f.run(false, &["preset", "pull"]);
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(f.read("state/overlay/marker"), b"original\n");
    assert_eq!(f.read("state/overlay/local-edit"), b"retain");
    assert_eq!(f.read("state/config.toml"), before);
    for out in [disable(), install()] {
        assert!(out.status.success(), "{out:?}");
    }
    assert!(copy.is_file());
    // A second call is a real network update, so the offline upstream must now fail.
    assert!(!f.run(false, &["preset", "pull"]).status.success());
    assert_eq!(f.read("state/overlay/local-edit"), b"retain");
}

#[test]
fn f15_unlinked_mirror_is_not_a_local_development_root() {
    let f = Fixture::new();
    write_shell_source(&f.0.join("remote"), "demo", "first");
    f.git(&["add", "shell"]);
    f.git(&["commit", "-qm", "command"]);
    assert!(f.link_git(false).status.success());
    assert!(
        f.run(false, &["preset", "overlay", "unlink"])
            .status
            .success()
    );
    let mirror = f.0.join("state/overlay");
    let grant = [
        "trust",
        "grant",
        "shell/demo/example",
        "--development",
        "--yes",
    ];
    for source in [Some(&mirror), None] {
        let mut cmd = f.command(false);
        if let Some(path) = source {
            cmd.env("SHINE_PRESETS", path);
        } else {
            fs::write(
                f.0.join("state/config.toml"),
                "presets_overlay_dir='overlay'\n",
            )
            .unwrap();
        }
        let listed = cmd.args(["shell", "list"]).output().unwrap();
        assert!(listed.status.success(), "{listed:?}");
        let mut cmd = f.command(false);
        if let Some(path) = source {
            cmd.env("SHINE_PRESETS", path);
        }
        let out = cmd.args(grant).output().unwrap();
        assert_failed_with(&out, "development trust");
        assert!(!f.0.join("state/trust.toml").exists());
    }
    let out = f.run(false, &["trust", "grant", "shell/demo/example", "--yes"]);
    assert!(out.status.success(), "{out:?}");
}

#[cfg(unix)]
#[test]
fn f15_development_grant_follows_the_physical_parent_of_a_local_source() {
    let f = Fixture::new();
    for name in ["remote", "manual"] {
        write_shell_source(&f.0.join(name).join("nested"), "demo", name);
    }
    let alias = f.0.join("alias");
    std::os::unix::fs::symlink(f.0.join("remote"), &alias).unwrap();
    let run = |args: &[&str]| {
        f.command(false)
            .env("SHINE_PRESETS", alias.join("nested"))
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&[
        "trust",
        "grant",
        "shell/demo/example",
        "--development",
        "--yes",
    ]);
    assert!(out.status.success(), "{out:?}");
    let inspect = || run(&["trust", "inspect", "shell/demo/example"]);
    assert!(String::from_utf8_lossy(&inspect().stdout).contains("development trusted"));
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(f.0.join("manual"), &alias).unwrap();
    let out = inspect();
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("source changed"),
        "{out:?}"
    );
}

#[test]
fn f15_managed_env_needs_checkout_evidence() {
    let f = Fixture::new();
    fs::write(f.0.join("remote/shine.env.toml"), "FROM_MIRROR='fixture'\n").unwrap();
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "env"]);
    assert!(f.link_git(false).status.success());
    let get = || f.run(false, &["env", "get", "FROM_MIRROR"]);
    assert_eq!(String::from_utf8_lossy(&get().stdout).trim(), "fixture");
    for (args, expected) in [
        (
            &["env", "set", "FROM_MIRROR", "other", "--overlay"][..],
            "managed mirrors are read-only",
        ),
        (
            &["env", "delete", "FROM_MIRROR", "--force"][..],
            "--overlay",
        ),
    ] {
        let rejected = f.run(false, args);
        assert_failed_with(&rejected, expected);
        assert_eq!(
            f.read("state/overlay/shine.env.toml"),
            b"FROM_MIRROR='fixture'\n"
        );
    }
    fs::rename(f.0.join("state/overlay/.git"), f.0.join("detached")).unwrap();
    let out = get();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        f.run(false, &["preset", "overlay", "unlink"])
            .status
            .success()
    );
}

#[test]
fn stage42_update_and_upgrade_reload_pulled_env_before_planning() {
    let f = Fixture::new();
    fs::write(f.0.join("project/shine.env.toml"), "TEAM='PROJECT_ONLY'\n").unwrap();
    fs::write(f.0.join("outside/shine.config.toml"), "bad=[").unwrap();
    let app = f.0.join("remote/app/demo");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("shine.toml"),"metadata_schema_version=2\ndest='~/demo'\n[permissions]\nschema_version=1\nenvironment=[{name='TEAM',sensitivity='plain'}]\n[[files]]\nsource='data'\ntransforms=['template']\n").unwrap();
    fs::write(app.join("data"), "selected @@TEAM@@").unwrap();
    let publish = |value: &str| {
        fs::write(
            f.0.join("remote/shine.env.toml"),
            format!("TEAM='{value}'\n"),
        )
        .unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", value]);
    };
    publish("one");
    let link = f.link_git(true);
    assert!(link.status.success(), "{link:?}");
    let run = |project, args: &[&str]| {
        let out = f.run(project, args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(true, &["install", "app/demo", "--yes"]);
    assert_eq!(f.read("demo/data"), b"selected one");
    let receipt = f.read("state/app-manifest.toml");
    publish("two");
    let preview = run(false, &["update", "app/demo", "--pull", "--diff"]);
    assert!(
        preview.contains("selected two") && !preview.contains("PROJECT_ONLY"),
        "{preview}"
    );
    assert_eq!(f.read("demo/data"), b"selected one");
    assert_eq!(f.read("state/app-manifest.toml"), receipt);
    publish("three");
    run(true, &["upgrade", "--pull", "--yes"]);
    assert_eq!(f.read("demo/data"), b"selected three");
    assert_ne!(f.read("state/app-manifest.toml"), receipt);
}
