//! Overlay scope and persistence through separate CLI invocations.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture(PathBuf);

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
        fs::write(root.join("state/config.toml"), "schema_version = 2\n").unwrap();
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
    fs::write(
        state.join("update-check.json"),
        serde_json::json!({
            "latest_version": env!("CARGO_PKG_VERSION"),
            "checked_at_unix_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
        })
        .to_string(),
    )
    .unwrap();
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
        let mut config = String::from("schema_version = 2\n");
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
        "schema_version=2\npresets_overlay_dir='../../manual'\n",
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
        "schema_version=2\npresets_overlay_dir='../../manual'\n",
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

#[test]
fn preset_pull_fast_forwards_an_external_base_in_a_repository_subdirectory() {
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
        f.0.join("project/shine.config.toml"),
        "presets_dir = '../external/presets'\n",
    )
    .unwrap();

    let out = f
        .command(true)
        .env("SHINE_PRESETS", f.0.join("external/presets"))
        .args(["preset", "pull"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(head(), expected);
    assert_eq!(f.read("external/presets/marker"), b"updated preset");
}

#[test]
fn managed_overlay_clones_and_updates_with_a_relative_state_directory() {
    for use_flag in [false, true] {
        let f = Fixture::new();
        let remote = toml::Value::try_from(f.0.join("remote")).unwrap();
        fs::write(
            f.0.join("state/config.toml"),
            format!("schema_version = 2\npresets_overlay_git = {remote}\n"),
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

#[test]
fn localized_pull_skips_plain_base_and_updates_git_overlay() {
    let f = Fixture::new();
    let expected = f.prepare_manual_overlay_update();
    let trace = f.0.join("git-trace.jsonl");
    let locale = "zh_CN.UTF-8";
    let output = f
        .command(true)
        .env("LC_ALL", locale)
        .env("LANGUAGE", "zh_CN")
        .env_remove("GIT_TRACE2_PARENT_SID")
        .env("GIT_TRACE2_EVENT", &trace)
        .env("GIT_TRACE2_ENV_VARS", "LC_ALL")
        .args(["preset", "pull"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(f.git(&["-C", "../manual", "rev-parse", "HEAD"]), expected);

    // Real Git records its incoming environment even when it has no Chinese catalog.
    let events: Vec<serde_json::Value> = fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let mut saw_probe = false;
    let mut saw_pull = false;
    for start in events
        .iter()
        .filter(|e| e["event"] == "start" && !e["sid"].as_str().unwrap().contains('/'))
    {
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
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid gitfile format"),
        "{output:?}"
    );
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
fn git_overlay_rebind_cannot_replace_existing_checkout_or_edit_config() {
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
        assert!(String::from_utf8_lossy(&output.stderr).contains("managed overlay already exists"));
        assert_eq!(fixture.read("state/config.toml"), global);
        assert_eq!(fixture.read("project/shine.config.toml"), project);
        assert_eq!(fixture.read("state/overlay/local-edit"), b"retain\n");
    }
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
            "schema_version = 2\npresets_overlay_git = {}\n",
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
