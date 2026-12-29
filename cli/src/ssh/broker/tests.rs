use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ssh_read_after_local_approval_does_not_wait_for_another_key() {
    use std::fs::File;
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};

    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty initializes both descriptors on success, with default settings.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: each fresh descriptor is transferred to exactly one File.
    let (mut terminal, mut local) =
        unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    let mut ssh = ssh_tty_input(&local).unwrap().unwrap();
    let nonblocking = |file: &File| {
        // SAFETY: F_GETFL reads the flags of this live descriptor.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        flags & libc::O_NONBLOCK != 0
    };
    assert!(!nonblocking(&local));
    assert!(nonblocking(&ssh));
    assert!(ssh_tty_input(&ssh).unwrap().is_none());

    let fd = ssh.as_raw_fd();
    let mut send = |line| {
        terminal.write_all(line).unwrap();
        let mut ready = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: ready points to one initialized pollfd for the live tty.
        assert_eq!(unsafe { libc::poll(&mut ready, 1, 5_000) }, 1);
        assert_ne!(ready.revents & libc::POLLIN, 0);
    };
    // SSH was notified about input, but the local confirmation consumed it.
    send(b"y\n");
    let mut buf = [0; 2];
    local.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"y\n");
    assert_eq!(
        ssh.read(&mut buf).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    send(b"z\n");
    ssh.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"z\n");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ssh_keeps_piped_input() {
    let (input, _output) = std::io::pipe().unwrap();
    assert!(ssh_tty_input(&input).unwrap().is_none());
}

#[test]
fn confirmation_accepts_plain_and_bracketed_paste_yes() {
    assert!(confirmation_approved("y\n"));
    assert!(confirmation_approved(" YES \r\n"));
    assert!(confirmation_approved("\u{1b}[200~y\u{1b}[201~\n"));
}

#[test]
fn confirmation_rejects_other_or_decorated_input() {
    assert!(!confirmation_approved(""));
    assert!(!confirmation_approved("n\n"));
    assert!(!confirmation_approved("y please\n"));
    assert!(!confirmation_approved("\u{1b}[200~yes\n"));
    assert!(!confirmation_approved("\u{1b}[31my\u{1b}[0m\n"));
}

#[test]
fn enrollment_details_use_bounded_vertical_lists() {
    let snapshot = WorkspaceSnapshot {
        workspace_path: "/srv/api/shine.workspace.toml".into(),
        workspace_contents: "version = 1".into(),
        mode: "production".into(),
        override_process_env: false,
        sources: vec![],
    };
    let allow = broker::BrokerAllow {
        mode: "production".into(),
        argv: vec!["bun".into(), "start".into()],
        release: vec!["FIRST_SECRET".into(), "SECOND_SECRET".into()],
        sources: vec![broker::BrokerSource {
            path: ".env.shine.toml".into(),
            sha256: "a".repeat(64),
            declared_secrets: vec!["FIRST_SECRET".into(), "SECOND_SECRET".into()],
        }],
    };

    let rendered = format_description_details("dev", &snapshot, &allow, "no exact match");
    assert!(rendered.contains("Command argv:\n  [0] bun\n  [1] start"));
    assert!(rendered.contains("Release secrets (2):\n  - FIRST_SECRET\n  - SECOND_SECRET"));
    assert!(rendered.contains("Declared secrets (2):\n      - FIRST_SECRET"));
    assert!(!rendered.contains("FIRST_SECRET, SECOND_SECRET"));
}

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

type TestFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
struct TestInteraction {
    guard_path: PathBuf,
    confirmations: AtomicUsize,
    reject: AtomicBool,
    displays: Mutex<Vec<String>>,
    prompts: Mutex<Vec<String>>,
}
impl TestInteraction {
    fn confirmation_count(&self) -> usize {
        self.confirmations.load(Ordering::SeqCst)
    }
}

struct GuardFile(PathBuf);
impl Drop for GuardFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
impl BrokerInteraction for TestInteraction {
    fn set_ssh_pid(&self, _: Option<u32>) {}
    fn confirm_prompt(&self, prompt: String) -> TestFuture<'_, LocalConfirmation> {
        Box::pin(async move {
            self.prompts.lock().unwrap().push(prompt);
            self.confirmations.fetch_add(1, Ordering::SeqCst);
            if self.reject.load(Ordering::SeqCst) {
                bail!("test confirmation rejected");
            }
            std::fs::write(&self.guard_path, b"active")?;
            Ok(LocalConfirmation::hold(GuardFile(self.guard_path.clone())))
        })
    }
    fn display_local(&self, contents: String) -> TestFuture<'_, ()> {
        Box::pin(async move {
            self.displays.lock().unwrap().push(contents);
            Ok(())
        })
    }
}
async fn test_session(
    root: &std::path::Path,
    mode: BrokerMode,
    trusted: bool,
) -> (Arc<BrokerSession>, Arc<TestInteraction>) {
    let mut config = Config::new_for_test(root);
    config.env.insert("TOKEN_SECRET".into(), "aGVsbG8=".into());
    let allow = if mode == BrokerMode::Serve {
        vec!["TOKEN".into()]
    } else {
        vec![]
    };
    let mut session = BrokerSession::prepare(
        &config,
        "dev",
        true,
        &[],
        &allow,
        trusted,
        mode == BrokerMode::Inspect,
        mode == BrokerMode::EnrollTrusted,
        mode == BrokerMode::EnrollTrusted,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    let interaction = attach_interaction(&mut session, root);
    (session, interaction)
}

fn attach_interaction(
    session: &mut Arc<BrokerSession>,
    root: &std::path::Path,
) -> Arc<TestInteraction> {
    let interaction = Arc::new(TestInteraction {
        guard_path: root.join("confirmation-active"),
        confirmations: AtomicUsize::new(0),
        reject: AtomicBool::new(false),
        displays: Mutex::new(Vec::new()),
        prompts: Mutex::new(Vec::new()),
    });
    Arc::get_mut(session).unwrap().interaction = interaction.clone();
    interaction
}
fn snapshot() -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        workspace_path: "/srv/api/shine.workspace.toml".into(),
        workspace_contents: "version = 1\n[env]\nfiles = ['env/development.toml']\n".into(),
        mode: "development".into(), override_process_env: false,
        sources: vec![broker::SourceSnapshot { path: "env/development.toml".into(), contents: "version = 1\n[secret]\nAPI_TOKEN = true\n[payload]\ndata = 'not-decrypted-by-inspection'\n".into() }],
    }
}

#[tokio::test]
async fn direct_requests_confirm_even_with_session_trust_and_rejections_consume_nonces() {
    let root = crate::test_support::make_temp_dir("shine-broker-interaction").await;
    let (session, interaction) = test_session(&root, BrokerMode::Serve, true).await;
    interaction.reject.store(true, Ordering::SeqCst);
    let nonce = "direct-rejected-nonce-0001";
    let request = async || session.handle_direct(&["TOKEN".into()], &[], nonce).await;
    let error = request().await.unwrap_err();
    assert_eq!(error.to_string(), "test confirmation rejected");
    assert_eq!(interaction.confirmation_count(), 1);
    assert!(!interaction.guard_path.exists());
    let replay = request().await.unwrap_err();
    assert!(replay.to_string().contains("already been used"));
    assert_eq!(interaction.confirmation_count(), 1);
    assert!(
        session
            .handle_direct(&["TOKEN=OTHER".into()], &[], "unauthorized-nonce-0001")
            .await
            .is_err()
    );
    assert_eq!(interaction.confirmation_count(), 1);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn workspace_policy_match_precedes_confirmation_and_trusted_session_only_skips_that_prompt() {
    let root = crate::test_support::make_temp_dir("shine-broker-policy").await;
    let (mut session, interaction) = test_session(&root, BrokerMode::Serve, true).await;
    let mut snapshot = snapshot();
    snapshot.workspace_contents = "version = 1\n[env]\nfiles = []\n".into();
    snapshot.sources.clear();
    let argv = vec!["bun".into(), "start".into()];
    Arc::get_mut(&mut session)
        .unwrap()
        .policies
        .policies
        .push(broker::BrokerPolicy {
            name: "exact".into(),
            ssh_target: "dev".into(),
            project: "demo".into(),
            workspace_sha256: broker::sha256(snapshot.workspace_contents.as_bytes()),
            remote_workspace: Some(snapshot.workspace_path.clone()),
            allow: vec![broker::allow_from_snapshot(&snapshot, &[], &argv).unwrap()],
        });
    assert!(
        session
            .handle_workspace(
                &snapshot,
                &["bun".into(), "other".into()],
                "workspace-mismatch-0001"
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("no SSH secret broker policy")
    );
    assert_eq!(interaction.confirmation_count(), 0);
    assert!(
        session
            .handle_workspace(&snapshot, &argv, "workspace-trusted-0001")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(interaction.confirmation_count(), 0);
    Arc::get_mut(&mut session).unwrap().trust_remote_session = false;
    interaction.reject.store(true, Ordering::SeqCst);
    assert_eq!(
        session
            .handle_workspace(&snapshot, &argv, "workspace-confirm-0001")
            .await
            .unwrap_err()
            .to_string(),
        "test confirmation rejected"
    );
    assert_eq!(interaction.confirmation_count(), 1);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn inspect_and_enroll_remain_metadata_only_and_enrollment_requires_confirmation() {
    for mode in [BrokerMode::Inspect, BrokerMode::EnrollTrusted] {
        let root = crate::test_support::make_temp_dir("shine-broker-metadata").await;
        let (session, interaction) = test_session(&root, mode, false).await;
        let snapshot = snapshot();
        let release = vec!["API_TOKEN".into()];
        let argv = vec!["bun".into(), "start".into()];
        assert!(
            session
                .handle_direct(&["TOKEN".into()], &argv, "forbidden-direct-0001")
                .await
                .is_err()
        );
        assert!(
            session
                .handle_workspace(&snapshot, &argv, "forbidden-workspace-0001")
                .await
                .is_err()
        );
        if mode == BrokerMode::EnrollTrusted {
            interaction.reject.store(true, Ordering::SeqCst);
            assert!(
                session
                    .handle_description(&snapshot, &release, &argv, "enroll-rejected-0001")
                    .await
                    .is_err()
            );
            assert!(!broker::policy_path(&session.config).exists());
            interaction.reject.store(false, Ordering::SeqCst);
        }
        let summary = session
            .handle_description(&snapshot, &release, &argv, "metadata-accepted-0001")
            .await
            .unwrap();
        assert!(!summary.contains("not-decrypted-by-inspection"));
        assert!(!interaction.guard_path.exists());
        if mode == BrokerMode::Inspect {
            assert_eq!(interaction.displays.lock().unwrap().len(), 1);
            assert_eq!(interaction.confirmation_count(), 0);
        } else {
            assert_eq!(interaction.confirmation_count(), 2);
            assert_eq!(
                broker::load_store(&session.config)
                    .await
                    .unwrap()
                    .policies
                    .len(),
                1
            );
        }
        tokio::fs::remove_dir_all(root).await.unwrap();
    }
}

#[test]
fn enrollment_diff_preserves_line_boundaries_and_escapes_controls() {
    assert_eq!(
        escape_multiline("-old\\\t\r\n+new\u{85}\u{1b}[2J\n"),
        "-old\\\\\\t\\r\n+new\\u{85}\\u{1b}[2J\n"
    );
}

#[tokio::test]
async fn enrollment_review_keeps_long_diff_tails_and_requires_fresh_confirmation() {
    let root = crate::test_support::make_temp_dir("shine-broker-long-review").await;
    let config = Config::new_for_test(&root);
    let mut original = snapshot();
    let prefix = format!("/{}", format!("{}/", "a\t".repeat(80)).repeat(20));
    original.sources[0].path = format!("{prefix}OLD.toml");
    let release = vec!["API_TOKEN".into()];
    let argv = vec!["bun".into(), "start".into()];
    let initial = broker::plan_remote_enrollment(
        &PolicyStore::default(),
        "dev",
        &original,
        &release,
        &argv,
        None,
    )
    .unwrap();
    broker::apply_remote_enrollment(&config, &initial)
        .await
        .unwrap();
    let path = broker::policy_path(&config);
    let before = tokio::fs::read(&path).await.unwrap();
    let (mut session, interaction) = test_session(&root, BrokerMode::EnrollTrusted, false).await;
    Arc::get_mut(&mut session).unwrap().enroll_update_policy = Some(initial.name);
    let mut changed = original.clone();
    changed.sources[0].path = format!("{prefix}NEW.toml");
    let describe = async |nonce: &str| {
        session
            .handle_description(&changed, &release, &argv, nonce)
            .await
    };
    let rejected_nonce = "long-review-rejected-0001";
    interaction.reject.store(true, Ordering::SeqCst);
    assert!(describe(rejected_nonce).await.is_err());
    assert_eq!(tokio::fs::read(&path).await.unwrap(), before);
    {
        let prompts = interaction.prompts.lock().unwrap();
        let diff = prompts[0].split_once("Policy diff:\n").unwrap().1;
        for (sign, tail) in [('-', "OLD.toml\""), ('+', "NEW.toml\"")] {
            let line = diff
                .lines()
                .find(|line| line.starts_with(&format!("{sign}path = ")))
                .unwrap();
            assert!(
                line.len() > 4096,
                "the fixture must exercise the old truncation limit"
            );
            assert_eq!(
                line,
                format!("{sign}path = \"{}{tail}", prefix.replace('\t', "\\\\t"))
            );
        }
        assert!(diff.chars().all(|ch| !ch.is_control() || ch == '\n'));
        assert!(!diff.contains("not-decrypted-by-inspection"));
    }
    interaction.reject.store(false, Ordering::SeqCst);
    // A rejected request's nonce cannot be reused to reach approval or mutation.
    assert!(describe(rejected_nonce).await.is_err());
    assert_eq!(interaction.confirmation_count(), 1);
    assert_eq!(tokio::fs::read(&path).await.unwrap(), before);
    describe("long-review-accepted-0001").await.unwrap();
    assert_eq!(interaction.confirmation_count(), 2);
    let stored = broker::load_store(&config).await.unwrap();
    assert_eq!(
        stored.policies[0].allow[0].sources[0].path,
        changed.sources[0].path
    );
    assert_eq!(stored.policies[0].allow[0].argv, argv);
    assert!(!interaction.guard_path.exists());
    assert!(!config.shine_dir().join("trust.toml").exists());
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[cfg(unix)]
#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "current_thread")]
async fn confirmation_guard_covers_real_decryption_success_failure_and_cancellation() {
    use std::os::unix::fs::PermissionsExt;
    let _environment = crate::test_support::env_lock();
    let root = crate::test_support::make_temp_dir("shine-broker-guard").await;
    let (session, interaction) = test_session(&root, BrokerMode::Serve, true).await;
    let tool_dir = root.join("tools");
    tokio::fs::create_dir_all(&tool_dir).await.unwrap();
    let script = tool_dir.join("gpg");
    let seen = root.join("decrypt-saw-confirmation");
    // This controlled local backend checks the guard while the production secret path is active.
    let write_backend = |body: &str| {
        let quote = |path: &std::path::Path| {
            format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
        };
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ -f {} ] || exit 23\n: > {}\n{body}\n",
                quote(&interaction.guard_path),
                quote(&seen)
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let path = std::env::join_paths(std::iter::once(tool_dir.clone()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    // SAFETY: the shared environment guard restores PATH and serializes participating tests.
    unsafe {
        std::env::set_var("PATH", path);
    }
    for (index, success) in [true, false].into_iter().enumerate() {
        write_backend(if success {
            "printf decrypted"
        } else {
            "exit 17"
        });
        let result = session
            .handle_direct(
                &["TOKEN".into()],
                &[],
                &format!("decrypt-result-nonce-{index:04}"),
            )
            .await;
        if success {
            assert_eq!(result.unwrap()["TOKEN"], "decrypted");
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("decrypting TOKEN_SECRET")
            );
        }
        assert!(seen.exists());
        assert!(!interaction.guard_path.exists());
        std::fs::remove_file(&seen).unwrap();
    }
    write_backend("exec /bin/sleep 60");
    let spawn_request = |nonce: &'static str| {
        let session = session.clone();
        tokio::spawn(async move { session.handle_direct(&["TOKEN".into()], &[], nonce).await })
    };
    let task = spawn_request("decrypt-cancel-nonce-0001");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !seen.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(interaction.guard_path.exists());
    let mut waiting = spawn_request("serialized-waiting-nonce-0001");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut waiting)
            .await
            .is_err()
    );
    assert_eq!(interaction.confirmation_count(), 3);
    assert!(
        session
            .handle_direct(&["TOKEN".into()], &[], "decrypt-cancel-nonce-0001")
            .await
            .unwrap_err()
            .to_string()
            .contains("already been used")
    );
    // The waiter must not prompt while the first request is decrypting.
    interaction.reject.store(true, Ordering::SeqCst);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .to_string(),
        "test confirmation rejected"
    );
    assert!(!interaction.guard_path.exists());
    assert_eq!(interaction.confirmation_count(), 4);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

fn file_request() -> super::super::file_broker::FileReleaseRequest {
    super::super::file_broker::FileReleaseRequest {
        operation: "export".into(),
        workspace_path: "/srv/app/shine.workspace.toml".into(),
        workspace_contents:
            "version=3\n[env]\ndefault_mode='production'\n[[file_groups.keys.files]]\nsource='key.enc'\ntarget='private/key'\n"
                .into(),
        mode: "production".into(),
        groups: vec!["keys".into()],
        release: vec!["key.enc".into()],
        ciphertexts: std::collections::BTreeMap::from([("key.enc".into(), "opaque".into())]),
        permissions: Default::default(),
        app: None,
    }
}

#[tokio::test]
async fn file_enrollment_keeps_identical_deployments_on_separate_hosts() {
    let root = crate::test_support::make_temp_dir("file-enroll-hosts").await;
    let request = file_request();
    for (host, count) in [("dev", 1), ("prod", 2), ("dev", 2)] {
        let (mut session, interaction) =
            test_session(&root, BrokerMode::EnrollTrusted, false).await;
        Arc::get_mut(&mut session).unwrap().ssh_target = host.into();
        let path = broker::policy_path(&session.config);
        let before = std::fs::read(&path).ok();
        let FileResult::Description(summary) = session
            .handle_files(&request, true, "enroll-files-0001")
            .await
            .unwrap()
        else {
            panic!("enrollment returned plaintext")
        };
        let store = broker::load_store(&session.config).await.unwrap();
        assert_eq!(store.file_policies.len(), count);
        let policy = store
            .file_policies
            .iter()
            .find(|p| p.ssh_target == host)
            .unwrap();
        assert_eq!(
            policy.descriptor,
            super::super::file_broker::descriptor(&request).unwrap()
        );
        if host == "dev" && count == 2 {
            assert!(summary.contains("current"));
            assert!(interaction.displays.lock().unwrap()[0].contains(&policy.name));
            assert_eq!(interaction.confirmation_count(), 0);
            assert_eq!(Some(std::fs::read(path).unwrap()), before);
        } else {
            assert!(summary.contains(&policy.name));
            let prompt = interaction.prompts.lock().unwrap()[0].clone();
            assert!(prompt.contains(&policy.name));
            assert!(prompt.contains(&format!("SSH target: {host}")));
            assert!(!prompt.contains("opaque"));
            session
                .handle_files(&request, true, "enroll-files-0002")
                .await
                .unwrap();
            assert_eq!(interaction.confirmation_count(), 1);
        }
    }
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn file_enrollment_preserves_legacy_names_and_requires_same_host_for_updates() {
    use super::super::file_broker::{FilePolicy, descriptor};
    let root = crate::test_support::make_temp_dir("file-enroll-legacy").await;
    let mut request = file_request();
    let old = descriptor(&request).unwrap();
    let name = format!("files-{}", &sha256_hex(old.as_bytes())[..16]);
    let config = Config::new_for_test(&root);
    let store = PolicyStore {
        version: 2,
        file_policies: vec![FilePolicy {
            name: name.clone(),
            ssh_target: "dev".into(),
            descriptor: old,
        }],
        ..Default::default()
    };
    broker::store::save_store(&config, &store).await.unwrap();
    let (mut session, interaction) = test_session(&root, BrokerMode::EnrollTrusted, false).await;
    let FileResult::Description(summary) = session
        .handle_files(&request, true, "legacy-files-0001")
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(summary.contains("current"));
    assert!(interaction.displays.lock().unwrap()[0].contains(&name));
    assert_eq!(interaction.confirmation_count(), 0);
    let session_mut = Arc::get_mut(&mut session).unwrap();
    session_mut.enroll_update_policy = Some(name.clone());
    session_mut.ssh_target = "prod".into();
    let error = session
        .handle_files(&request, true, "legacy-files-0002")
        .await
        .err()
        .unwrap();
    assert!(!error.to_string().contains("dev"));
    let warning = interaction.displays.lock().unwrap()[1].clone();
    assert!(warning.contains("dev") && warning.contains("prod"));
    assert_eq!(interaction.confirmation_count(), 0);
    assert_eq!(broker::load_store(&config).await.unwrap(), store);

    Arc::get_mut(&mut session).unwrap().ssh_target = "dev".into();
    request
        .ciphertexts
        .insert("key.enc".into(), "changed".into());
    interaction.reject.store(true, Ordering::SeqCst);
    assert!(
        session
            .handle_files(&request, true, "legacy-files-0003")
            .await
            .is_err()
    );
    assert_eq!(broker::load_store(&config).await.unwrap(), store);
    let prompt = interaction.prompts.lock().unwrap()[0].clone();
    for field in [
        name.as_str(),
        "SSH target: dev",
        &sha256_hex(b"opaque"),
        &sha256_hex(b"changed"),
    ] {
        assert!(prompt.contains(field), "{prompt}");
    }
    interaction.reject.store(false, Ordering::SeqCst);
    session
        .handle_files(&request, true, "legacy-files-0004")
        .await
        .unwrap();
    let mut expected = store;
    expected.file_policies[0].descriptor = descriptor(&request).unwrap();
    assert_eq!(broker::load_store(&config).await.unwrap(), expected);
    // The session still holds the original descriptor. It cannot report that binding
    // as current after a successful update or a subsequent local removal.
    for removed in [false, true] {
        if removed {
            expected.file_policies.clear();
            broker::store::save_store(&config, &expected).await.unwrap();
        }
        let nonce = format!("legacy-files-stale-{removed}");
        assert!(
            session
                .handle_files(&file_request(), true, &nonce)
                .await
                .is_err()
        );
        assert_eq!(interaction.confirmation_count(), 2);
        assert_eq!(broker::load_store(&config).await.unwrap(), expected);
    }
    tokio::fs::remove_dir_all(root).await.unwrap();
}

fn age_probe(root: &std::path::Path) -> PathBuf {
    let tools = root.join("tools");
    std::fs::create_dir(&tools).unwrap();
    let source = tools.join("age.rs");
    std::fs::write(&source, r#"
use std::{env,fs,io::Write,path::PathBuf};
fn main() {
    let mut log=fs::OpenOptions::new().append(true).create(true).open("calls").unwrap();
    let args:Vec<_>=env::args_os().skip(1).collect();
    if env::current_exe().unwrap().file_stem().unwrap()=="gpg" {
        writeln!(log,"gpg").unwrap();
        assert!(std::path::Path::new("confirmation-active").exists());
        assert_eq!(args[0],"--decrypt");
        std::io::stdout().write_all(&fs::read(args.last().unwrap()).unwrap()).unwrap();
        return;
    }
    if args[0]=="--version" { println!("1.3.0"); writeln!(log,"version").unwrap(); return; }
    assert_eq!(args.len(),4);
    assert_eq!(args[0],"-d");
    assert_eq!(args[1],"-i");
    let expected=PathBuf::from(env::var_os("SHINE_CONFIG_DIR").unwrap()).join("age/identity.txt");
    assert_eq!(PathBuf::from(&args[2]),expected);
    assert_eq!(fs::read(&args[2]).unwrap(),b"authorized");
    writeln!(log,"{}",if std::path::Path::new("confirmation-active").exists() {"approved"} else {"forwarded"}).unwrap();
    let data=fs::read(&args[3]).unwrap();
    std::io::stdout().write_all(data.strip_prefix(b"age-encryption.org/v1\n").unwrap_or(&data)).unwrap();
}
"#).unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&source)
            .arg("--out-dir")
            .arg(&tools)
            .status()
            .unwrap()
            .success()
    );
    tools
}

#[tokio::test]
async fn f08_broker_rechecks_the_whole_request_before_the_first_gpg_call() {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use std::fs;
    let guard = crate::test_support::env_lock();
    let root = crate::test_support::make_temp_dir("broker-default-change").await;
    let tools = age_probe(&root);
    let exe = std::env::consts::EXE_SUFFIX;
    fs::copy(
        tools.join(format!("age{exe}")),
        tools.join(format!("gpg{exe}")),
    )
    .unwrap();
    let state = root.join("state");
    fs::create_dir_all(state.join("age")).unwrap();
    let default = state.join("age/identity.txt");
    fs::write(state.join("config.toml"), "schema_version=2\n").unwrap();
    fs::write(
        root.join("shine.config.toml"),
        "age_identity='ignored'\n[env]\nONE_SECRET='b25l'\nTWO_SECRET='age:dHdv'\n",
    )
    .unwrap();
    // SAFETY: env_lock restores cwd and overrides. Only the two probes are on PATH.
    unsafe {
        std::env::set_var("SHINE_CONFIG_DIR", &state);
        std::env::remove_var("SHINE_PRESETS");
        std::env::set_var("PATH", &tools);
    }
    std::env::set_current_dir(&root).unwrap();
    let keys = ["ONE".to_owned(), "TWO".to_owned()];
    let argv = ["tool".to_owned()];
    let mut workspace = snapshot();
    workspace.workspace_contents = "version=1\n[env]\nfiles=['first.toml','second.toml']\n".into();
    workspace.sources = [
        ("first.toml", "ONE", "one", ""),
        ("second.toml", "TWO", "two", "age:"),
    ]
    .into_iter()
    .map(|(path, key, value, prefix)| {
        let payload = B64.encode(format!("version=1\n[values]\n{key}='{value}'\n"));
        broker::SourceSnapshot {
            path: path.into(),
            contents: format!(
                "version=1\n[secret]\n{key}=true\n[payload]\ndata='{prefix}{payload}'\n"
            ),
        }
    })
    .collect();
    let mut gpg_only = workspace.clone();
    gpg_only.workspace_contents = "version=1\n[env]\nfiles=['first.toml']\n".into();
    gpg_only.sources.truncate(1);
    let calls = root.join("calls");
    let mut premature = Vec::new();
    for (before, after) in [(true, true), (true, false), (false, true)] {
        if before {
            fs::write(&default, "authorized").unwrap();
        }
        assert_eq!(default.is_file(), before);
        let config = Config::load_read_only().await.unwrap();
        // Model the successful startup prompt without granting release approval.
        config.record_identity_review_for_test();
        let mut session = BrokerSession::prepare(
            &config,
            "dev",
            true,
            &[],
            &keys,
            false,
            false,
            false,
            false,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        let interaction = attach_interaction(&mut session, &root);
        for (name, source, release) in [
            ("mixed", &workspace, &keys[..]),
            ("gpg", &gpg_only, &keys[..1]),
        ] {
            Arc::get_mut(&mut session)
                .unwrap()
                .policies
                .policies
                .push(broker::BrokerPolicy {
                    name: name.into(),
                    ssh_target: "dev".into(),
                    project: "demo".into(),
                    workspace_sha256: broker::sha256(source.workspace_contents.as_bytes()),
                    remote_workspace: Some(source.workspace_path.clone()),
                    allow: vec![broker::allow_from_snapshot(source, release, &argv).unwrap()],
                });
        }
        if !after {
            fs::remove_file(&default).unwrap();
        } else if !before {
            fs::write(&default, "authorized").unwrap();
        }
        for route in ["direct", "workspace"] {
            let result = if route == "direct" {
                session
                    .handle_direct(&keys, &argv, "direct-mixed-0001")
                    .await
            } else {
                session
                    .handle_workspace(&workspace, &argv, "workspace-mixed-0001")
                    .await
            };
            if before == after {
                let values = result.unwrap();
                assert_eq!((&*values["ONE"], &*values["TWO"]), ("one", "two"));
                assert_eq!(
                    fs::read_to_string(&calls).unwrap(),
                    "gpg\nversion\napproved\n"
                );
            } else {
                let error = result.unwrap_err();
                assert!(
                    Config::is_identity_selection_error(&error),
                    "{route}: {error:#}"
                );
                if calls.exists() {
                    premature.push((before, after, route, fs::read_to_string(&calls).unwrap()));
                }
            }
            if calls.exists() {
                fs::remove_file(&calls).unwrap();
            }
        }
        let values = session
            .handle_direct(&keys[..1], &argv, "direct-only-gpg-0001")
            .await
            .unwrap();
        assert_eq!(values["ONE"], "one");
        let values = session
            .handle_workspace(&gpg_only, &argv, "workspace-only-gpg-0001")
            .await
            .unwrap();
        assert_eq!(values["ONE"], "one");
        assert_eq!(fs::read_to_string(&calls).unwrap(), "gpg\ngpg\n");
        fs::remove_file(&calls).unwrap();
        assert_eq!(interaction.confirmation_count(), 4);
        if after {
            fs::remove_file(&default).unwrap();
        }
    }
    drop(guard);
    fs::remove_dir_all(root).unwrap();
    assert!(
        premature.is_empty(),
        "backend ran before identity rejection: {premature:?}"
    );
}

#[tokio::test]
async fn f08_broker_checks_temp_before_hybrid_file_selection() {
    let guard = crate::test_support::env_lock();
    let root = crate::test_support::make_temp_dir("broker-hybrid-temp").await;
    let tools = age_probe(&root);
    let mirror = root.join("overlay");
    std::fs::create_dir(&mirror).unwrap();
    std::fs::create_dir(root.join("age")).unwrap();
    std::fs::write(root.join("age/identity.txt"), "authorized").unwrap();
    let mut request = file_request();
    request.ciphertexts.insert(
        "key.enc".into(),
        include_str!("../../secret/hybrid-vector.txt").trim().into(),
    );
    let config = Config::new_for_test(&root);
    // SAFETY: env_lock restores cwd and all overrides, even on panic.
    unsafe {
        std::env::set_var("SHINE_CONFIG_DIR", &root);
        std::env::set_var("PATH", &tools);
        for key in ["TMPDIR", "TMP", "TEMP"] {
            std::env::set_var(key, &mirror);
        }
    }
    std::env::set_current_dir(&root).unwrap();
    let err = super::super::file_broker::decrypt(&config, &request)
        .await
        .unwrap_err();
    assert!(!root.join("calls").exists(), "{err:#}");
    assert!(
        std::fs::read_dir(&mirror).unwrap().next().is_none(),
        "{err:#}"
    );
    assert!(format!("{err:#}").contains("read-only"), "{err:#}");
    drop(guard);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn file_release_requires_separate_policy_and_rejection_consumes_nonce() {
    let root = crate::test_support::make_temp_dir("file-broker-authorization").await;
    let (mut session, interaction) = test_session(&root, BrokerMode::Serve, false).await;
    let request = file_request();
    let error = session
        .handle_files(&request, false, "no-file-policy-0001")
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("matching local file policy"));
    assert_eq!(interaction.confirmation_count(), 0);
    Arc::get_mut(&mut session)
        .unwrap()
        .policies
        .file_policies
        .push(super::super::file_broker::FilePolicy {
            name: "keys".into(),
            ssh_target: "dev".into(),
            descriptor: super::super::file_broker::descriptor(&request).unwrap(),
        });
    interaction.reject.store(true, Ordering::SeqCst);
    let rejected_request = async || {
        session
            .handle_files(&request, false, "file-rejected-0001")
            .await
            .err()
            .expect("file release should be denied")
    };
    let error = rejected_request().await;
    assert_eq!(error.to_string(), "test confirmation rejected");
    assert_eq!(interaction.confirmation_count(), 1);
    let error = rejected_request().await;
    assert!(error.to_string().contains("already been used"));
    Arc::get_mut(&mut session).unwrap().trust_remote_session = true;
    let mut changed = request;
    changed.workspace_path = "/other/shine.workspace.toml".into();
    assert!(
        session
            .handle_files(&changed, false, "file-tampered-0001")
            .await
            .is_err()
    );
    assert_eq!(interaction.confirmation_count(), 1);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn file_inspection_never_releases_plaintext() {
    let root = crate::test_support::make_temp_dir("file-broker-inspect").await;
    let (session, interaction) = test_session(&root, BrokerMode::Inspect, false).await;
    let request = file_request();
    assert!(matches!(
        session
            .handle_files(&request, true, "file-inspect-0001")
            .await
            .unwrap(),
        FileResult::Description(_)
    ));
    assert_eq!(interaction.confirmation_count(), 0);
    assert!(
        session
            .handle_files(&request, false, "file-inspect-0002")
            .await
            .is_err()
    );
    assert!(!interaction.displays.lock().unwrap()[0].contains("opaque"));
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[tokio::test]
async fn f08_broker_and_ssh_use_local_identity_with_independent_release_approval() {
    use super::super::resolve_forwarded_env;
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use shine_core::runtime::secret_files::{AppReleaseBinding, SecretFilePermissions};
    let _guard = crate::test_support::env_lock();
    let root = crate::test_support::make_temp_dir("broker-execution").await;
    let state = root.join("state");
    std::fs::create_dir_all(state.join("age")).unwrap();
    std::fs::write(state.join("age/identity.txt"), "authorized").unwrap();
    std::fs::create_dir(root.join("age")).unwrap();
    std::fs::write(root.join("age/identity.txt"), "decoy").unwrap();
    let tools = age_probe(&root);
    std::fs::write(
        state.join("config.toml"),
        "schema_version=2\nsecret_backend='age'\n[env]\nTOKEN_SECRET='account'",
    )
    .unwrap();
    std::fs::write(
        root.join("shine.config.toml"),
        "secret_backend='gpg'\n[env]\nTOKEN_SECRET='age:cHJvamVjdA=='",
    )
    .unwrap();
    // SAFETY: env_lock serializes environment changes and restores cwd and overrides.
    unsafe {
        std::env::set_var("SHINE_CONFIG_DIR", &state);
        std::env::remove_var("SHINE_PRESETS");
        std::env::set_var("PATH", &tools);
    }
    std::env::set_current_dir(&root).unwrap();
    let config = Config::load_read_only().await.unwrap();
    let calls = root.join("calls");
    assert!(
        resolve_forwarded_env(&config, &[], &["TOKEN".into(), "MISSING".into()])
            .await
            .is_err()
    );
    assert!(!calls.exists());
    assert_eq!(
        resolve_forwarded_env(&config, &[], &["TOKEN=REMOTE".into()])
            .await
            .unwrap()["REMOTE"],
        "project"
    );
    assert_eq!(std::fs::read(&calls).unwrap(), b"version\nforwarded\n");
    std::fs::remove_file(&calls).unwrap();
    let mut session = BrokerSession::prepare(
        &config,
        "dev",
        true,
        &[],
        &["TOKEN".to_owned()],
        false,
        false,
        false,
        false,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(session.direct[0].ciphertext, "age:cHJvamVjdA==");
    assert_eq!(session.config.secret_backend.as_deref(), Some("age"));
    assert!(!session.config.is_project_config());
    let interaction = attach_interaction(&mut session, &root);
    interaction.reject.store(true, Ordering::SeqCst);
    let direct = ["TOKEN".into()];
    assert!(
        session
            .handle_direct(&direct, &[], "f08-direct-denied")
            .await
            .is_err()
    );
    assert!(!calls.exists());
    interaction.reject.store(false, Ordering::SeqCst);
    std::fs::write(
        root.join("shine.config.toml"),
        "[env]\nTOKEN_SECRET='replacement'\n",
    )
    .unwrap();
    assert_eq!(
        session
            .handle_direct(&direct, &[], "f08-direct-allowed")
            .await
            .unwrap()["TOKEN"],
        "project"
    );

    let mut snapshot = snapshot();
    let data = B64.encode(b"version=1\n[values]\nAPI_TOKEN='workspace'\n");
    snapshot.sources[0].contents = snapshot.sources[0]
        .contents
        .replace("not-decrypted-by-inspection", &format!("age:{data}"));
    let argv = ["tool".into()];
    Arc::get_mut(&mut session)
        .unwrap()
        .policies
        .policies
        .push(broker::BrokerPolicy {
            name: "exact".into(),
            ssh_target: "dev".into(),
            project: "demo".into(),
            workspace_sha256: broker::sha256(snapshot.workspace_contents.as_bytes()),
            remote_workspace: Some(snapshot.workspace_path.clone()),
            allow: vec![
                broker::allow_from_snapshot(&snapshot, &["API_TOKEN".into()], &argv).unwrap(),
            ],
        });
    assert_eq!(
        session
            .handle_workspace(&snapshot, &argv, "f08-workspace-allow")
            .await
            .unwrap()["API_TOKEN"],
        "workspace"
    );
    let mut request = file_request();
    request.ciphertexts.insert(
        "key.enc".into(),
        format!("age:{}", B64.encode(b"age-encryption.org/v1\n\x00\xff")),
    );
    for operation in ["export", "install"] {
        if operation == "install" {
            request.operation = operation.into();
            request.app = Some(AppReleaseBinding {
                category: "demo".into(),
                metadata: "demo".into(),
                snapshot_sha256: "a".repeat(64),
            });
            request.permissions.insert(
                "private/key".into(),
                SecretFilePermissions {
                    uid: None,
                    gid: None,
                    mode: 0o600,
                },
            );
        }
        let count = interaction.confirmation_count();
        assert!(
            session
                .handle_files(&request, false, &format!("f08-files-deny-{operation}"))
                .await
                .is_err()
        );
        assert_eq!(interaction.confirmation_count(), count);
        Arc::get_mut(&mut session)
            .unwrap()
            .policies
            .file_policies
            .push(super::super::file_broker::FilePolicy {
                name: operation.into(),
                ssh_target: "dev".into(),
                descriptor: super::super::file_broker::descriptor(&request).unwrap(),
            });
        let FileResult::Plain(files) = session
            .handle_files(&request, false, &format!("f08-files-allow-{operation}"))
            .await
            .unwrap()
        else {
            panic!("expected file release")
        };
        assert_eq!(files[0].as_slice(), b"\x00\xff");
    }
    assert_eq!(interaction.confirmation_count(), 5);
    assert_eq!(
        std::fs::read_to_string(calls).unwrap(),
        "version\napproved\n".repeat(4)
    );
    drop(_guard);
    std::fs::remove_dir_all(root).unwrap();
}
