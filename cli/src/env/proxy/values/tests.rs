use super::*;
use crate::config::ProxySource;
use std::{fs, path::PathBuf};

async fn prepare(mut config: Config, manifest: &ProxyManifest, command: &str) -> Result<Prepared> {
    config.apply_project(None).await?;
    super::prepare(config, manifest, command, cfg!(windows)).await
}

struct Fixture {
    root: PathBuf,
    _guard: crate::test_support::TestEnvironmentGuard,
}

impl Fixture {
    async fn new() -> Self {
        Self::isolated(false).await
    }

    async fn isolated(with_git: bool) -> Self {
        let root = crate::test_support::make_temp_dir("shine-proxy-values")
            .await
            .canonicalize()
            .unwrap();
        let guard = crate::test_support::env_lock();
        for dir in ["state/age", "tools", "home", "work/child", "overlay"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::env::set_current_dir(root.join("work/child")).unwrap();
        // SAFETY: env_lock serializes and restores the test environment and cwd.
        unsafe {
            for key in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
                std::env::set_var(key, root.join("home"));
            }
            std::env::set_var("SHINE_CONFIG_DIR", root.join("state"));
            if with_git {
                for (key, _) in std::env::vars_os() {
                    if key.to_string_lossy().starts_with("GIT_") {
                        std::env::remove_var(key);
                    }
                }
                std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
                std::env::set_var("GIT_CONFIG_GLOBAL", root.join("home/gitconfig"));
                std::env::set_var("GIT_TEMPLATE_DIR", root.join("tools"));
            } else {
                std::env::set_var("PATH", root.join("tools"));
            }
            std::env::remove_var("SHINE_PRESETS");
            std::env::remove_var("SUDO_USER");
        }
        Self {
            root,
            _guard: guard,
        }
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.root.join(path), text).unwrap();
    }

    #[cfg(unix)]
    async fn with_tools() -> Self {
        let f = Self::new().await;
        f.install_tools();
        f
    }

    #[cfg(unix)]
    fn install_tools(&self) {
        use std::os::unix::fs::PermissionsExt;
        for name in ["age", "gpg"] {
            let path = format!("tools/{name}");
            self.write(
                &path,
                &format!(
                    r#"#!/bin/sh
if [ "$1" = --version ]; then
    echo '{name} version' >> "$HOME/calls"
    if [ -f "$HOME/version" ]; then
        read -r version < "$HOME/version"
        if [ "$version" = fail ]; then exit 1; fi
        echo "$version"
        exit 0
    fi
    echo 1.3.0
    exit 0
fi
echo '{name} decrypt' >> "$HOME/calls"
for arg do
    case "$arg" in */identity.txt|*/selected.txt) echo "$arg" >> "$HOME/calls";; esac
done
if [ -f "$HOME/fail" ]; then exit 2; fi
if [ -f "$HOME/change" ]; then echo "URL='other'" > "$HOME/../work/shine.env.toml"; fi
if [ -f "$HOME/change-head" ]; then echo "ref: refs/heads/gone" > "$HOME/../state/overlay/.git/HEAD"; fi
if [ -f "$HOME/{name}-output" ]; then
    read -r value < "$HOME/{name}-output"
    printf '%s' "$value"
    exit 0
fi
printf '{name}-value'
"#
                ),
            );
            fs::set_permissions(self.root.join(path), fs::Permissions::from_mode(0o700)).unwrap();
        }
        self.write("home/calls", "");
    }

    #[cfg(unix)]
    fn calls(&self) -> String {
        fs::read_to_string(self.root.join("home/calls")).unwrap()
    }

    async fn grant(
        &self,
        source: ProxySource,
        specs: &[&str],
        enabled: bool,
        user: &str,
    ) -> (Config, ProxyManifest) {
        let state = self.root.join("state");
        let target = self.root.join("tools/demo");
        let id = "7cd318e3-5b25-411b-a534-8184e580a5ce";
        let pairs: Vec<_> = specs
            .iter()
            .map(|s| s.split_once('=').unwrap_or((s, s)))
            .collect();
        let bytes = serde_json::to_vec(&(
            "shine.env-proxy.binding.v1",
            id,
            &state,
            "demo",
            &target,
            "bound-v1",
            pairs,
            source,
        ))
        .unwrap();
        let binding = format!("sha256:{}", shine_core::digest::sha256_hex(&bytes));
        let policy = match source {
            ProxySource::Inherit => "inherit",
            ProxySource::Project => "project",
        };
        self.write(
            "state/config.toml",
            &format!(
                "schema_version=2\n{user}\n[[env_proxy]]\ncommand='demo'\ngrant_id='{id}'\n\
             source='{policy}'\nmappings={specs:?}\nenabled={enabled}\n"
            ),
        );
        let config = Config::load_global_runtime_for_dry_run().await.unwrap();
        let manifest = ProxyManifest {
            entries: [(
                "demo".into(),
                super::super::Receipt::Bound {
                    format: "bound-v1".into(),
                    migration: None,
                    target,
                    binding,
                },
            )]
            .into(),
        };
        (config, manifest)
    }

    async fn values(&self, source: ProxySource, user: &str) -> Result<SensitiveValues> {
        let (config, manifest) = self
            .grant(source, &["TOKEN=AUTH", "TOKEN=COPY", "URL"], true, user)
            .await;
        Ok(prepare(config, &manifest, "demo").await?.values)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::env::set_current_dir(self.root.parent().unwrap()).unwrap();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

const USER: &str = "[env]\nTOKEN='personal'\nURL='personal-url'";

#[cfg(unix)]
#[tokio::test]
async fn f17_proxy_discards_decryption_when_authorization_changes() {
    use super::super::{install, set_enabled, verified_launch};
    use tokio::time::{Duration, sleep, timeout};
    for change in [
        "user", "project", "rebind", "target", "launcher", "receipt", "nearer", "sidecar", "none",
    ] {
        let f = Fixture::with_tools().await;
        f.write("work/shine.config.toml", "# unchanged\n");
        f.write(
            "state/config.toml",
            "schema_version=2\n[env]\nTOKEN_SECRET='YQ=='\n",
        );
        f.write(
            "tools/gpg",
            r#"#!/bin/sh
echo decrypt >> "$HOME/calls"
i=0
while [ ! -e "$HOME/resume" ]; do
    i=$((i+1))
    [ "$i" -lt 600 ] || exit 1
    /bin/sleep 0.02
done
printf value
"#,
        );
        let target = f.root.join("tools/demo");
        fs::copy(f.root.join("tools/age"), &target).unwrap();
        let initial = Config::load_global_runtime_for_dry_run().await.unwrap();
        install(&initial, "demo", &["TOKEN".into()], None, Some(&target))
            .await
            .unwrap();
        let config = Config::load_global_runtime_for_dry_run().await.unwrap();
        let launch = verified_launch(
            &config,
            None,
            "demo",
            false,
            Config::load_global_runtime_for_dry_run(),
            async |current| current.apply_project(None).await,
            |program| {
                assert_eq!(change, "none", "stale input reached spawn");
                assert!(
                    program
                        .as_std()
                        .get_envs()
                        .any(|(k, v)| k == "TOKEN" && v == Some("value".as_ref()))
                );
                for name in ["proxy-lifecycle.lock", "config-write.lock"] {
                    let file = fs::File::options()
                        .read(true)
                        .write(true)
                        .open(config.shine_dir().join(name))?;
                    assert!(matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)));
                }
                Ok(())
            },
        );
        let update = async {
            while f.calls().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
            let current = Config::load_read_only_without_env().await.unwrap();
            let result = match change {
                "rebind" => {
                    install(
                        &config,
                        "demo",
                        &["TOKEN=OTHER".into()],
                        None,
                        Some(&target),
                    )
                    .await
                }
                "user" | "project" => {
                    set_enabled(&current, "demo", false, change == "project").await
                }
                _ => {
                    match change {
                        "target" => {
                            let replacement = f.root.join("tools/replacement");
                            fs::copy(&target, &replacement).unwrap();
                            fs::rename(replacement, &target).unwrap();
                        }
                        "launcher" => f.write("state/bin/demo", "changed"),
                        "receipt" => f.write("state/proxy-manifest.toml", "[entries]\n"),
                        "nearer" => f.write("work/child/shine.config.toml", ""),
                        "sidecar" => f.write("work/shine.env.toml", "TOKEN='new'"),
                        "none" => (),
                        _ => unreachable!(),
                    }
                    Ok(())
                }
            };
            f.write("home/resume", "");
            result.unwrap();
        };
        let result = timeout(Duration::from_secs(10), async {
            tokio::join!(launch, update).0
        })
        .await;
        f.write("home/resume", "");
        let result = result.expect("blocked management");
        if change == "none" {
            result.unwrap();
        } else {
            let err = result.unwrap_err();
            assert!(format!("{err:#}").contains("changed"), "{change}: {err:#}");
        }
        assert_eq!(f.calls(), "decrypt\n");
    }
}

#[tokio::test]
async fn f10_proxy_partial_project_never_mixes_sources() {
    let f = Fixture::new().await;
    for partial in ["URL='project-url'", "TOKEN_SECRET='invalid'", "TOKEN=''"] {
        f.write("work/shine.config.toml", &format!("[env]\n{partial}"));
        for source in [ProxySource::Inherit, ProxySource::Project] {
            let err = f.values(source, USER).await.unwrap_err();
            let message = err.to_string();
            let missing = if partial.starts_with("URL") {
                "TOKEN"
            } else {
                "URL"
            };
            assert!(message.contains(&format!(
                "incomplete proxy values in project scope. Missing: {missing}"
            )));
            assert!(!message.contains("project-url") && !message.contains("invalid"));
        }
    }
}

#[tokio::test]
async fn f10_proxy_project_plaintext_precedes_user_ciphertext() {
    let f = Fixture::new().await;
    f.write("work/shine.config.toml", "[env]\nTOKEN='project'");
    f.write("work/shine.env.toml", "URL='project-url'");
    for source in [ProxySource::Inherit, ProxySource::Project] {
        let values = f
            .values(source, "[env]\nTOKEN_SECRET='invalid'")
            .await
            .unwrap();
        assert_eq!(values["AUTH"], "project");
        assert_eq!(values["COPY"], "project");
        assert_eq!(values["URL"], "project-url");
    }
}

#[tokio::test]
async fn f10_proxy_strict_source_requires_project_values() {
    let f = Fixture::new().await;
    for marker in [None, Some("[env]\nUNRELATED='other'")] {
        if let Some(text) = marker {
            f.write("work/shine.config.toml", text);
        }
        assert_eq!(
            f.values(ProxySource::Inherit, USER).await.unwrap()["AUTH"],
            "personal"
        );
        assert!(f.values(ProxySource::Project, USER).await.is_err());
    }
    for user in ["", "[env]\nTOKEN='alone'"] {
        assert!(f.values(ProxySource::Inherit, user).await.is_err());
    }
}

#[tokio::test]
async fn f10_proxy_user_layers_and_project_discovery_are_rechecked() {
    let f = Fixture::new().await;
    f.write("overlay/shine.env.toml", "TOKEN='overlay'\nURL='old'");
    f.write("state/shine.env.toml", "EXTRA=''");
    f.write("work/shine.config.toml", "[env]\nOTHER='ignored'");
    let (config, manifest) = f
        .grant(
            ProxySource::Inherit,
            &["TOKEN", "URL", "PROXY_HOST", "EXTRA"],
            true,
            "presets_overlay_dir='../overlay'\n[env]\nURL='user'\nEXTRA='old'",
        )
        .await;
    let result = prepare(config, &manifest, "demo").await.unwrap();
    let values = result.verified_values().unwrap();
    assert_eq!(values["TOKEN"], "overlay");
    assert_eq!(values["URL"], "user");
    assert_eq!(values["PROXY_HOST"], "127.0.0.1");
    assert_eq!(values["EXTRA"], "");
    for path in ["work/shine.env.toml", "work/child/shine.config.toml"] {
        f.write(path, "");
        assert!(result.verified_values().is_err());
        fs::remove_file(f.root.join(path)).unwrap();
        result.verified_values().unwrap();
    }
    f.write("state/shine.env.toml", "EXTRA='changed'");
    assert!(result.verified_values().is_err());
    fs::create_dir(f.root.join("work/child/shine.config.toml")).unwrap();
    assert!(f.values(ProxySource::Inherit, USER).await.is_err());
}

#[tokio::test]
async fn f10_proxy_tracks_packed_and_detached_managed_heads() {
    let f = Fixture::isolated(true).await;
    let dir = f.root.join("state/overlay");
    fs::create_dir(&dir).unwrap();
    crate::git_pull::test_overlay(&dir).await;
    f.write("state/overlay/shine.env.toml", "TOKEN='overlay'");
    let (config, manifest) = f
        .grant(
            ProxySource::Inherit,
            &["TOKEN"],
            true,
            "presets_overlay_git='fixture'",
        )
        .await;
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["pack-refs", "--all", "--prune"]);
    let packed = prepare(config.clone(), &manifest, "demo").await.unwrap();
    assert_eq!(packed.verified_values().unwrap()["TOKEN"], "overlay");
    let refs = dir.join(".git/packed-refs");
    let saved = fs::read(&refs).unwrap();
    fs::write(&refs, "").unwrap();
    assert!(packed.verified_values().is_err());
    fs::write(&refs, saved).unwrap();
    packed.verified_values().unwrap();
    git(&["checkout", "--detach", "HEAD"]);
    assert!(packed.verified_values().is_err());
    let detached = prepare(config.clone(), &manifest, "demo").await.unwrap();
    detached.verified_values().unwrap();
    git(&["commit", "--allow-empty", "-m", "same tree"]);
    assert!(detached.verified_values().is_err());
    for name in [
        "../config",
        "nested/../../config",
        "nested/branch\njunk",
        "nested/branch ",
        "nested\\outside",
        "C:outside",
    ] {
        f.write(
            "state/overlay/.git/HEAD",
            &format!("ref: refs/heads/{name}\n"),
        );
        assert!(config.managed_env_binding().is_err());
    }
}

#[tokio::test]
async fn f10_proxy_rechecks_managed_source_with_unchanged_env() {
    let f = Fixture::isolated(true).await;
    let dir = f.root.join("state/overlay");
    fs::create_dir(&dir).unwrap();
    crate::git_pull::test_overlay(&dir).await;
    f.write(
        "state/overlay/shine.env.toml",
        "TOKEN='overlay'\nURL='overlay-url'",
    );
    let user = "presets_overlay_git='fixture'";
    let (config, manifest) = f
        .grant(
            ProxySource::Inherit,
            &["TOKEN=AUTH", "TOKEN=COPY", "URL"],
            true,
            user,
        )
        .await;
    let prepared = prepare(config.clone(), &manifest, "demo").await.unwrap();
    assert_eq!(prepared.verified_values().unwrap()["AUTH"], "overlay");
    let local = dir.join(".git/config");
    let original = fs::read_to_string(&local).unwrap();
    for changed in [
        original
            .lines()
            .filter(|s| !s.contains("overlayBinding"))
            .collect::<Vec<_>>()
            .join("\n"),
        original.replace("fixture", "other"),
    ] {
        fs::write(&local, changed).unwrap();
        assert!(prepare(config.clone(), &manifest, "demo").await.is_err());
        assert!(prepared.verified_values().is_err());
        fs::write(&local, &original).unwrap();
        prepared.verified_values().unwrap();
    }
    fs::remove_file(local).unwrap();
    assert!(prepared.verified_values().is_err());
    f.write(
        "work/shine.config.toml",
        "[env]\nTOKEN='project'\nURL='project-url'",
    );
    assert_eq!(
        f.values(ProxySource::Inherit, user).await.unwrap()["AUTH"],
        "project"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn f17_proxy_checks_managed_commit_after_waiting_for_final_locks() {
    for branch in ["main", "main\u{a0}", "main\u{3000}"] {
        check_branch_during_lock_wait(branch).await;
    }
}

#[cfg(unix)]
async fn check_branch_during_lock_wait(branch: &str) {
    use super::super::{install, verified_launch};
    use crate::config::lock_runtime;
    use std::os::unix::fs::PermissionsExt;
    use tokio::time::{Duration, sleep, timeout};

    let f = Fixture::isolated(true).await;
    let state = f.root.join("state");
    let dir = state.join("overlay");
    fs::create_dir(&dir).unwrap();
    crate::git_pull::test_overlay(&dir).await;
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    // Keep a separate main pointing to the old commit if trimming would
    // select it instead of the checked-out branch.
    git(&["branch", "-M", "main"]);
    if branch != "main" {
        git(&["checkout", "-b", branch]);
    }
    assert_eq!(
        git(&["symbolic-ref", "HEAD"]),
        format!("refs/heads/{branch}\n").as_bytes()
    );
    let tools = f.root.join("tools");
    let target = tools.join("demo");
    f.write("tools/demo", "fixture, never executed");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    // SAFETY: Fixture owns cwd and the process environment.
    unsafe { std::env::set_var("PATH", path) };
    f.write(
        "state/config.toml",
        "schema_version=2\npresets_overlay_git='fixture'",
    );
    f.write("state/overlay/shine.env.toml", "TOKEN='overlay'");
    let runtime = Config::load_global_runtime_for_dry_run().await.unwrap();
    install(
        &runtime,
        "demo",
        &["TOKEN=CHILD".into()],
        None,
        Some(&target),
    )
    .await
    .unwrap();
    for change in [false, true] {
        let (send, receive) = tokio::sync::oneshot::channel();
        let launch = verified_launch(
            &runtime,
            None,
            "demo",
            false,
            Config::load_global_runtime_for_dry_run(),
            async |config| {
                config.apply_project(None).await?;
                // A competing writer holds only the second lock. Wait until
                // preparation is finished and the launcher has taken the first.
                let writer = lock_runtime(config.shine_dir()).await?;
                send.send(writer).unwrap_or_else(|_| panic!("writer lost"));
                Ok(())
            },
            |program| {
                assert!(!change, "stale managed overlay reached spawn");
                assert!(
                    program
                        .as_std()
                        .get_envs()
                        .any(|(k, v)| k == "CHILD" && v == Some("overlay".as_ref()))
                );
                Ok(())
            },
        );
        let writer = async {
            let _config_lock = receive.await.unwrap();
            let lock = fs::File::options()
                .read(true)
                .write(true)
                .open(state.join("proxy-lifecycle.lock"))
                .unwrap();
            loop {
                match lock.try_lock() {
                    Err(fs::TryLockError::WouldBlock) => break,
                    Ok(()) => lock.unlock().unwrap(),
                    Err(e) => panic!("{e}"),
                }
                sleep(Duration::from_millis(5)).await;
            }
            if change {
                let unchanged = || {
                    [".git/HEAD", ".git/config", "shine.env.toml"]
                        .map(|file| fs::read(dir.join(file)).unwrap())
                };
                let before = unchanged();
                let commit = git(&["rev-parse", "HEAD"]);
                git(&["commit", "--allow-empty", "-m", "same tree"]);
                assert_ne!(git(&["rev-parse", "HEAD"]), commit);
                if branch != "main" {
                    assert_eq!(git(&["rev-parse", "main"]), commit);
                }
                assert_eq!(unchanged(), before);
            }
        };
        let result = timeout(Duration::from_secs(12), async {
            tokio::join!(launch, writer).0
        })
        .await
        .unwrap();
        assert_eq!(result.is_err(), change, "{result:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_rechecks_managed_head_after_decryption() {
    let f = Fixture::isolated(true).await;
    let dir = f.root.join("state/overlay");
    fs::create_dir(&dir).unwrap();
    crate::git_pull::test_overlay(&dir).await;
    f.install_tools();
    let old = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(f.root.join("tools")).chain(std::env::split_paths(&old)),
    )
    .unwrap();
    // SAFETY: Fixture owns the environment. Use the fixture GPG and retain Git.
    unsafe { std::env::set_var("PATH", path) };
    f.write("home/change-head", "");
    f.write(
        "state/overlay/shine.env.toml",
        "TOKEN_SECRET='YQ=='\nURL='overlay-url'",
    );
    let local = fs::read(dir.join(".git/config")).unwrap();
    let error = f
        .values(ProxySource::Inherit, "presets_overlay_git='fixture'")
        .await
        .unwrap_err();
    assert_eq!(f.calls(), "gpg decrypt\n");
    assert_eq!(fs::read(dir.join(".git/config")).unwrap(), local);
    assert!(
        error.to_string().contains("missing managed overlay commit"),
        "{error:#}"
    );
}

#[tokio::test]
async fn f10_proxy_retired_overlay_only_allows_complete_project() {
    let f = Fixture::new().await;
    f.write("work/shine.config.toml", "presets_overlay_dir='retired'");
    for state in ["missing", "valid", "broken"] {
        if state != "missing" {
            fs::create_dir_all(f.root.join("work/retired")).unwrap();
            f.write(
                "work/retired/shine.env.toml",
                if state == "valid" {
                    "TOKEN='obsolete'\nURL='old'"
                } else {
                    "broken=["
                },
            );
        }
        for source in [ProxySource::Inherit, ProxySource::Project] {
            let err = f.values(source, USER).await.unwrap_err();
            assert!(err.to_string().contains("legacy project overlay"));
        }
    }
    f.write("state/shine.env.toml", "broken=[");
    f.write("work/shine.env.toml", "TOKEN='project'\nURL='project-url'");
    for source in [ProxySource::Inherit, ProxySource::Project] {
        assert_eq!(f.values(source, USER).await.unwrap()["AUTH"], "project");
    }
}

#[tokio::test]
async fn f10_proxy_disabled_checks_receipt_and_restrictions_before_skipping_values() {
    let f = Fixture::new().await;
    f.write("state/shine.env.toml", "broken=[");
    f.write("work/shine.env.toml", "broken=[");
    for (enabled, project) in [
        (false, ""),
        (true, "[proxy]\ndisable=['demo']"),
        (
            true,
            "[[env_proxy]]\ncommand='demo'\nwith=['OLD']\nenabled=false",
        ),
    ] {
        f.write("work/shine.config.toml", project);
        let (config, manifest) = f.grant(ProxySource::Project, &["TOKEN"], enabled, "").await;
        assert!(
            prepare(config.clone(), &ProxyManifest::default(), "demo")
                .await
                .is_err()
        );
        let result = prepare(config, &manifest, "demo").await.unwrap();
        assert!(result.verified_values().unwrap().is_empty());
        f.write("work/shine.config.toml", "# changed");
        assert!(result.verified_values().is_err());
    }
    f.write(
        "work/shine.config.toml",
        "[[env_proxy]]\ncommand='demo'\nwith=['OLD']",
    );
    let (config, manifest) = f.grant(ProxySource::Project, &["TOKEN"], false, "").await;
    assert!(prepare(config, &manifest, "demo").await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_ciphertext_wins_within_scope_and_aliases_decrypt_once() {
    let f = Fixture::with_tools().await;
    let user = "age_identity='relative'\n[env]\nTOKEN_SECRET='YQ=='\nURL='user-url'";
    f.write("state/shine.env.toml", "TOKEN='user-plain'");
    f.write("work/shine.config.toml", "age_identities=[]");
    let values = f.values(ProxySource::Inherit, user).await.unwrap();
    assert_eq!(values["AUTH"], "gpg-value");
    assert_eq!(values["COPY"], values["AUTH"]);
    assert_eq!(f.calls(), "gpg decrypt\n");

    f.write(
        "work/shine.env.toml",
        "TOKEN='project-plain'\nURL='project-url'",
    );
    let values = f.values(ProxySource::Inherit, user).await.unwrap();
    assert_eq!(values["AUTH"], "project-plain");
    assert_eq!(f.calls(), "gpg decrypt\n");
    // Explicit --with retains encrypted-first lookup across the merged Env.
    let explicit = Config::load_read_only().await.unwrap();
    let values = workspace::resolve_explicit_values(&explicit, &["TOKEN".into()])
        .await
        .unwrap();
    assert_eq!(values["TOKEN"], "gpg-value");

    f.write("home/calls", "");
    f.write("work/shine.config.toml", "[env]\nTOKEN_SECRET='Yg=='");
    let values = f.values(ProxySource::Project, user).await.unwrap();
    assert_eq!(values["AUTH"], "gpg-value");
    assert_eq!(values["COPY"], values["AUTH"]);
    assert_eq!(values["URL"], "project-url");
    assert_eq!(f.calls(), "gpg decrypt\n");
    f.write("home/fail", "");
    let error = f.values(ProxySource::Inherit, user).await.unwrap_err();
    assert!(!format!("{error:#}").contains("Yg=="));
    assert_eq!(f.calls(), "gpg decrypt\ngpg decrypt\n");
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_preflights_whole_batch_before_first_gpg() {
    let f = Fixture::with_tools().await;
    f.write("state/age/identity.txt", "synthetic");
    f.write("state/relative", "synthetic");
    f.write("work/child/relative", "synthetic");
    let missing = f.root.join("missing");
    let mixed = "[env]\nTOKEN_SECRET='YQ=='\nURL_SECRET='age:Yg=='";
    for (project, user) in [
        ("", "age_identity='relative'".into()),
        ("age_identity='old'", String::new()),
        ("age_identities=[]", String::new()),
        ("", format!("age_identity='{}'", missing.display())),
        (
            "",
            format!(
                "age_identities=['{}','{}']",
                f.root.join("state/age/identity.txt").display(),
                missing.display()
            ),
        ),
    ] {
        f.write("work/shine.config.toml", project);
        let error = f
            .values(ProxySource::Inherit, &format!("{user}\n{mixed}"))
            .await
            .unwrap_err();
        let message = if user.contains("missing") {
            "age identity file not found"
        } else {
            "automatic proxy cannot confirm"
        };
        assert!(error.to_string().contains(message), "{error:#}");
    }
    for second in ["age:bad!", "hybrid:bad!", "bad!", ""] {
        let project = format!("[env]\nTOKEN_SECRET='YQ=='\nURL_SECRET='{second}'");
        f.write("work/shine.config.toml", &project);
        assert!(f.values(ProxySource::Inherit, USER).await.is_err());
    }
    assert_eq!(f.calls(), "");
    f.write(
        "work/shine.config.toml",
        "[env]\nTOKEN_SECRET='age:YQ=='\nURL_SECRET='Yg=='",
    );
    fs::rename(f.root.join("tools/gpg"), f.root.join("hidden")).unwrap();
    assert!(f.values(ProxySource::Inherit, USER).await.is_err());
    assert_eq!(f.calls(), "");
    fs::rename(f.root.join("hidden"), f.root.join("tools/gpg")).unwrap();
    f.write("work/shine.config.toml", mixed);
    let values = f.values(ProxySource::Inherit, USER).await.unwrap();
    assert_eq!(values["COPY"], "gpg-value");
    assert_eq!(values["URL"], "age-value");
    assert_eq!(
        f.calls(),
        format!(
            "age version\ngpg decrypt\nage version\nage decrypt\n{}\n",
            f.root.join("state/age/identity.txt").display()
        )
    );
    f.write("home/calls", "");
    fs::remove_file(f.root.join("tools/age")).unwrap();
    assert!(f.values(ProxySource::Inherit, USER).await.is_err());
    assert_eq!(f.calls(), "");
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_checks_gpg_execute_permission_before_age_release() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::with_tools().await;
    f.write("state/age/identity.txt", "synthetic");
    let gpg = f.root.join("tools/gpg");
    fs::set_permissions(&gpg, fs::Permissions::from_mode(0o600)).unwrap();
    let vector = include_str!("../../../secret/hybrid-vector.txt").trim();
    for second in ["Yg==", vector] {
        f.write(
            "work/shine.config.toml",
            &format!("[env]\nTOKEN_SECRET='age:YQ=='\nURL_SECRET='{second}'"),
        );
        let error = f
            .values(ProxySource::Project, "hybrid_decrypt_backend='gpg'")
            .await
            .unwrap_err();
        assert_eq!(f.calls(), "", "{error:#}");
        assert!(error.to_string().contains("gpg"), "{error:#}");
    }

    // PATH lookup must continue past the non-executable entry.
    let later = f.root.join("later");
    fs::create_dir(&later).unwrap();
    fs::copy(&gpg, later.join("gpg")).unwrap();
    fs::set_permissions(later.join("gpg"), fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::join_paths([f.root.join("tools"), later]).unwrap();
    // SAFETY: Fixture holds env_lock until the original PATH is restored.
    unsafe { std::env::set_var("PATH", path) };
    f.write(
        "work/shine.config.toml",
        "[env]\nTOKEN_SECRET='age:YQ=='\nURL_SECRET='Yg=='",
    );
    let values = f.values(ProxySource::Project, "").await.unwrap();
    assert_eq!(values["AUTH"], "age-value");
    assert_eq!(values["URL"], "gpg-value");
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_mixed_age_version_failure_precedes_any_decryption() {
    let f = Fixture::with_tools().await;
    f.write("state/age/identity.txt", "synthetic");
    let vector = include_str!("../../../secret/hybrid-vector.txt").trim();
    for second in ["age:Yg==", vector] {
        f.write(
            "work/shine.config.toml",
            &format!("[env]\nTOKEN_SECRET='YQ=='\nURL_SECRET='{second}'"),
        );
        for version in ["1.2.1", "invalid", "fail"] {
            f.write("home/calls", "");
            f.write("home/version", &format!("{version}\n"));
            let error = f
                .values(ProxySource::Inherit, "hybrid_decrypt_backend='age'")
                .await
                .unwrap_err();
            assert_eq!(f.calls(), "age version\n", "{version}: {error:#}");
        }
    }
    // Even the new version probe must honor the mirror's reserved paths.
    f.write("home/calls", "");
    let mirror = f.root.join("state/overlay");
    fs::create_dir(&mirror).unwrap();
    // SAFETY: Fixture holds env_lock through restoration.
    unsafe { std::env::set_var("TMPDIR", &mirror) };
    let error = f
        .values(ProxySource::Inherit, "hybrid_decrypt_backend='age'")
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("read-only"));
    assert_eq!(f.calls(), "");
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_age_uses_user_paths_and_rechecks_before_delivery() {
    let f = Fixture::with_tools().await;
    f.write("state/age/identity.txt", "synthetic");
    f.write("state/selected.txt", "synthetic");
    f.write("work/shine.config.toml", "[env]\nTOKEN_SECRET='age:YQ=='");
    for (path, user) in [
        ("state/age/identity.txt", String::new()),
        (
            "state/selected.txt",
            format!(
                "age_identity='{}'",
                f.root.join("state/selected.txt").display()
            ),
        ),
    ] {
        f.write("home/calls", "");
        let (config, manifest) = f.grant(ProxySource::Project, &["TOKEN"], true, &user).await;
        let prepared = prepare(config, &manifest, "demo").await.unwrap();
        assert_eq!(prepared.verified_values().unwrap()["TOKEN"], "age-value");
        assert_eq!(
            f.calls(),
            format!(
                "age version\nage decrypt\n{}\n",
                f.root.join(path).display()
            )
        );
        fs::remove_file(f.root.join(path)).unwrap();
        assert!(prepared.verified_values().is_err());
    }
    f.write(
        "work/shine.config.toml",
        "[env]\nTOKEN_SECRET='YQ=='\nURL='x'",
    );
    f.write("home/change", "");
    let error = f.values(ProxySource::Project, USER).await.unwrap_err();
    assert!(error.to_string().contains("configuration changed"));
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_hybrid_auto_selection_skips_non_executable_gpg() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::with_tools().await;
    fs::set_permissions(f.root.join("tools/gpg"), fs::Permissions::from_mode(0o600)).unwrap();
    f.write("state/age/identity.txt", "synthetic");
    // The mock age unwrap uses the ADR 0084 test vector.
    let vector = include_str!("../../../secret/hybrid-vector.txt").trim();
    let material = STANDARD.encode([&[9; 24][..], &[7; 32]].concat());
    f.write(
        "home/age-output",
        &format!("shine-hybrid-key-v1:{material}\n"),
    );
    f.write(
        "work/shine.config.toml",
        &format!("[env]\nTOKEN_SECRET='{vector}'\nURL='x'"),
    );

    // An explicit choice stays binding even when the other tool would succeed.
    let error = f
        .values(ProxySource::Project, "hybrid_decrypt_backend='gpg'")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("gpg"));
    assert_eq!(f.calls(), "");

    let values = f.values(ProxySource::Project, "").await.unwrap();
    assert_eq!(values["AUTH"], "secret\n");
    assert_eq!(values["COPY"], values["AUTH"]);
    assert_eq!(
        f.calls(),
        format!(
            "age version\nage version\nage decrypt\n{}\n",
            f.root.join("state/age/identity.txt").display()
        )
    );
    f.write("home/calls", "");
    fs::remove_file(f.root.join("state/age/identity.txt")).unwrap();
    let error = f.values(ProxySource::Project, "").await.unwrap_err();
    assert!(error.to_string().contains("no hybrid decrypt candidate"));
    assert_eq!(f.calls(), "");
}

#[cfg(unix)]
#[tokio::test]
async fn f10_proxy_hybrid_requires_unambiguous_choice_and_never_retries() {
    let f = Fixture::with_tools().await;
    f.write("state/age/identity.txt", "synthetic");
    let vector = include_str!("../../../secret/hybrid-vector.txt").trim();
    f.write(
        "work/shine.config.toml",
        &format!("[env]\nTOKEN_SECRET='YQ=='\nURL_SECRET='{vector}'"),
    );
    assert!(
        f.values(ProxySource::Project, "age_identity='relative'")
            .await
            .is_err()
    );
    assert_eq!(f.calls(), "");
    let err = f.values(ProxySource::Project, "").await.unwrap_err();
    assert!(err.to_string().contains("both hybrid backends"));
    assert_eq!(f.calls(), "age version\n");
    // Model an available interactive terminal even under nextest's pipes.
    // The same chooser must work for explicit use and never run for the proxy.
    secret::hybrid::TEST_TERMINAL_PROMPT
        .scope(|| Ok(BackendKind::Gpg), async {
            let mut config = Config::load_global_runtime_for_dry_run().await.unwrap();
            assert_eq!(
                secret::hybrid::select_for_batch(&mut config).await.unwrap(),
                BackendKind::Gpg
            );
            f.write("home/calls", "");
            let err = f.values(ProxySource::Project, "").await.unwrap_err();
            assert!(err.to_string().contains("both hybrid backends"));
            assert_eq!(f.calls(), "age version\n");
        })
        .await;
    f.write(
        "work/shine.config.toml",
        &format!("[env]\nTOKEN_SECRET='{vector}'\nURL='x'"),
    );
    f.write("home/fail", "");
    assert!(
        f.values(ProxySource::Project, "hybrid_decrypt_backend='gpg'")
            .await
            .is_err()
    );
    assert_eq!(f.calls(), "age version\ngpg decrypt\n");
}
