//! Coordinate existing lifecycle owners; never treat the configuration directory as disposable.
use super::receipt;
use crate::persist::OutputPath;
use crate::{
    apps, config::Config, core_runtime, env, legacy_serve, output::escape_controls, shells, sys,
};
use anyhow::{Context, Result, bail, ensure};
use shine_core::{
    lifecycle::{LifecycleOperation, LifecycleStatus},
    plan::{PlanActionV1, PlanV1},
    runtime::{CoreRuntime, RealHost, ShellPlanRequest, SysRunManifest},
};
use std::{
    collections::BTreeSet,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
};

pub(crate) fn confirm_removal(prompt: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    ensure!(
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        "approval requires a terminal; review --dry-run and pass --yes to apply"
    );
    ensure!(
        dialoguer::Confirm::new()
            .with_prompt(prompt)
            .default(false)
            .interact()?,
        "uninstall cancelled"
    );
    Ok(())
}

fn show(path: &Path) -> String {
    escape_controls(&path.display().to_string())
}

fn exists(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("inspecting {}", show(path))),
    }
}

fn check_recovery(config: &Config) -> Result<()> {
    for (journal, domain) in [
        ("app-operation-journal.toml", "app"),
        ("app-secret-operation.json", "app"),
        ("shell-operation-journal.toml", "shell"),
        ("sys-operation-journal.toml", "sys"),
    ] {
        ensure!(
            !exists(&config.shine_dir().join(journal))?,
            "recovery required: review `shine {domain} recover`, then retry"
        );
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Work {
    app: bool,
    shell: bool,
    sys: Vec<String>,
    proxies: Vec<String>,
}
impl Work {
    fn any(&self) -> bool {
        self.app || self.shell || !self.sys.is_empty() || !self.proxies.is_empty()
    }
}

fn has_work(plan: PlanV1, domain: &str) -> Result<bool> {
    ensure!(
        plan.is_ready(),
        "{domain} uninstall is blocked; inspect `shine {domain} uninstall --dry-run`"
    );
    Ok(plan.steps.iter().any(|s| {
        s.action != PlanActionV1::None
            && !(s.action == PlanActionV1::Preserve
                && (s.target == domain
                    || s.diagnostic_codes
                        .iter()
                        .any(|c| c.starts_with("app_cache_retained_for_")))
                && s.resource.as_deref() == Some("preset-cache"))
    }))
}

async fn inventory(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    os: &str,
    skipped: &BTreeSet<PathBuf>,
    keep_shell: bool,
) -> Result<Work> {
    check_recovery(config)?;
    let app = has_work(runtime.inventory_app_uninstall(skipped).await?, "app")?;
    let shell = !keep_shell
        && has_work(
            runtime
                .plan_shells(ShellPlanRequest {
                    operation: LifecycleOperation::Uninstall,
                    target: None,
                    purge: true,
                    force: false,
                    input_versions: Default::default(),
                })
                .await?,
            "shell",
        )?;
    let mut sys = Vec::new();
    let manifest = SysRunManifest::inspect(&RealHost, config.shine_dir()).await?;
    for entry in &manifest.entries {
        ensure!(
            entry.os_id == os,
            "Sys records for {} remain; finish cleanup on their original platform",
            escape_controls(&entry.os_id)
        );
        if entry.managed || entry.receipt.is_some() {
            manifest.unique_entry(os, &entry.item_id)?;
            sys.push(entry.item_id.clone());
        }
    }
    Ok(Work {
        app,
        shell,
        sys,
        proxies: env::proxy::installed_commands(config).await?,
    })
}

async fn run_domains(
    config: &Config,
    installation: &crate::lifecycle_plan::RuntimeDirectory,
    runtime: &CoreRuntime<RealHost>,
    work: &Work,
    dry_run: bool,
    yes: bool,
) -> Result<BTreeSet<PathBuf>> {
    let mut skipped = BTreeSet::new();
    if work.app {
        let result = apps::uninstall_reviewed(config, None, false, dry_run, yes).await?;
        for outcome in result.outcomes {
            if outcome.status == LifecycleStatus::Skipped
                && outcome.resource.as_deref() == Some("purge")
                && outcome
                    .diagnostic_codes
                    .iter()
                    .any(|code| code.starts_with("app_cache_retained_for_"))
            {
                skipped.insert(runtime.context().presets_dir.join(outcome.target));
            }
        }
    }
    if work.shell && dry_run {
        shells::handle_uninstall_approved(config, None, dry_run, yes).await?;
    }
    for item in &work.sys {
        sys::handle_uninstall_approved(config, item, dry_run, yes).await?;
    }
    for proxy in &work.proxies {
        env::proxy::review_self_removal(config, installation, proxy, dry_run, yes).await?;
    }
    Ok(skipped)
}

// A receipt, grant or fingerprint key is collectible only after its owner is idle.
// Persistent lock files remain in place so waiters keep sharing the same inode.
const STATE: &[&str] = &[
    "app-secret-manifest.json",
    "app-secret-fingerprint.key",
    "sys-manifest.toml",
    "proxy-manifest.toml",
    "trust.toml",
    "ssh-secret-broker.toml",
    "shell-manifest.toml",
];
const LOCKS: &[&str] = &[
    "app-lifecycle.lock",
    "shell-lifecycle.lock",
    "sys-lifecycle.lock",
    "proxy-lifecycle.lock",
    "self-install.lock",
    "trust.lock",
    "ssh-secret-broker.lock",
];

#[derive(PartialEq, Eq)]
struct Cleanup {
    sys_detach: Option<shine_core::runtime::SysDetach>,
    files: Vec<(PathBuf, String)>,
    // Only the Shell transaction may remove these scripts.
    shell_scripts: Vec<(PathBuf, String)>,
    loaders: Vec<(PathBuf, String, String)>,
    notices: Vec<String>,
    programs: receipt::Programs,
    keep_shell: bool,
    protected_copies: Vec<PathBuf>,
    copies: Vec<receipt::CopyReceipt>,
    config_edit: Option<(PathBuf, String, String)>,
}

fn regular_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    if !exists(path)? {
        return Ok(None);
    }
    const LIMIT: u64 = 16 * 1024 * 1024;
    let file = crate::env::workspace::file_groups::platform::open_read(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "cannot safely inspect {}",
        show(path)
    );
    #[cfg(windows)]
    ensure!(
        !crate::env::workspace::file_groups::platform::is_link(&meta),
        "linked path: {}",
        show(path)
    );
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "oversized file: {}",
        show(path)
    );
    Ok(Some(bytes))
}

fn has_linked_component(path: &Path, root: &Path) -> bool {
    path.ancestors().take_while(|p| *p != root).any(|p| {
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| crate::env::workspace::file_groups::platform::is_link(&m))
    })
}

fn check_config_edit(config: &Config, path: &Path, windows: bool) -> Result<()> {
    config.config_target(path)?;
    // ReplaceFileW recovery must identify the original at its backup name.
    // Check this before domain cleanup and again under the final locks.
    if windows {
        crate::env::workspace::file_groups::platform::path_identity(path).with_context(|| {
            format!("checking configuration before replacement: {}", show(path))
        })?;
    }
    Ok(())
}

impl Cleanup {
    async fn capture(config: &Config, runtime: &CoreRuntime<RealHost>, os: &str) -> Result<Self> {
        let mut files = Vec::new();
        let mut shell_scripts = Vec::new();
        let mut loaders = Vec::new();
        let copies = receipt::load(config)?;
        let protected_copies = receipt::verify(&copies)?;
        let programs = receipt::Programs::discover(config, &copies, &protected_copies)?;
        let mut notices = Vec::new();
        let mut keep_shell = !programs.last();
        let mut sys_detach = None;
        if programs.last() {
            match runtime.review_sys_detach(os).await {
                Ok(Some(plan))
                    if !plan.missing()
                        && config.schema_version
                            == crate::config::CURRENT_RUNTIME_SCHEMA_VERSION =>
                {
                    sys_detach = Some(plan)
                }
                Ok(None) => {}
                Ok(Some(_)) => bail!(
                    "Run shine state migrate or resolve the missing owner with shine sys detach before self uninstall."
                ),
                Err(e) => bail!(
                    "Cannot safely detach Sys integration: {e:#}. Resolve it before self uninstall."
                ),
            }
            for profile in runtime.managed_shell_profiles().await? {
                let path = &profile.path;
                let reason = if has_linked_component(path, &runtime.context().shine_dir) {
                    "linked"
                } else {
                    let Some(bytes) = regular_bytes(path)? else {
                        continue;
                    };
                    // A second hard link shares the file even when the generated bytes match.
                    if crate::env::workspace::file_groups::platform::path_identity(path).is_err() {
                        "shared or unverifiable"
                    } else if !profile.matches(&bytes) {
                        "modified"
                    } else {
                        shell_scripts.push((profile.path, shine_core::digest::sha256_hex(&bytes)));
                        continue;
                    }
                };
                keep_shell = true;
                notices.push(format!(
                    "Retain {reason} Shell script: {}. Review manually.",
                    show(path)
                ));
            }
            use shine_core::runtime::ShellType;
            for shell in ShellType::ALL {
                let mut paths = shells::shell_config_paths_for_core(&shell, &config.home_dir)?;
                if os == "macos" && shell == ShellType::Zsh {
                    paths.push(config.home_dir.join(".zprofile"));
                }
                for path in paths {
                    let sys_only = path.ends_with(".zprofile");
                    if has_linked_component(&path, &config.home_dir) {
                        notices.push(format!(
                            "Retain linked startup file: {}. Review loading blocks manually.",
                            show(&path)
                        ));
                        keep_shell |= !sys_only;
                        continue;
                    }
                    let Some(bytes) = regular_bytes(&path)? else {
                        continue;
                    };
                    let bytes = sys_detach
                        .as_ref()
                        .and_then(|p| p.startup_after(&path))
                        .unwrap_or(&bytes);
                    let Ok(text) = std::str::from_utf8(bytes) else {
                        notices.push(format!(
                            "Retain non-UTF-8 startup file: {}. Review manually.",
                            show(&path)
                        ));
                        keep_shell |= !sys_only;
                        continue;
                    };
                    let mut desired = text.to_string();
                    if !sys_only {
                        match shine_core::runtime::detach_account_shell_loader(
                            text,
                            shell,
                            &config.home_dir,
                            config.bin_dir(),
                        ) {
                            Ok(Some(clean)) => desired = clean,
                            Ok(None) => (),
                            Err(e) => {
                                keep_shell = true;
                                notices.push(format!(
                                    "Retain Shell loader in {}: {e}. Review manually.",
                                    show(&path)
                                ));
                            }
                        }
                    }
                    if desired != text {
                        loaders.push((path, shine_core::digest::sha256_hex(bytes), desired));
                    }
                }
            }
        }
        for name in STATE {
            if (keep_shell && matches!(*name, "shell-manifest.toml" | "trust.toml"))
                || (!programs.last() && *name == "sys-manifest.toml")
            {
                continue;
            }
            let path = config.shine_dir().join(name);
            if let Some(bytes) = regular_bytes(&path)? {
                if *name == "app-secret-fingerprint.key" {
                    ensure!(
                        bytes.len() == 32,
                        "invalid App fingerprint key; preserve state and inspect before retrying"
                    );
                }
                files.push((path, shine_core::digest::sha256_hex(&bytes)));
            }
        }
        if files
            .iter()
            .any(|(p, _)| p.ends_with("ssh-secret-broker.toml"))
        {
            env::broker::load_store(config).await?;
        }
        let path = config.global_config_path();
        let mut config_edit = None;
        if !copies.is_empty()
            && let Some(bytes) = regular_bytes(&path)?
        {
            let mut doc: toml_edit::DocumentMut = std::str::from_utf8(&bytes)?
                .parse()
                .map_err(crate::config::config_parse_error)?;
            if let Some(dest) = doc
                .get("self_install_dest")
                .and_then(toml_edit::Item::as_str)
                && receipt::contains_destination(
                    &copies,
                    &crate::config::resolve_config_path(Path::new(dest), config.shine_dir()),
                )
            {
                doc.remove("self_install_dest");
                config_edit = Some((
                    path,
                    shine_core::digest::sha256_hex(&bytes),
                    doc.to_string(),
                ));
            }
        }
        Ok(Self {
            sys_detach,
            files,
            shell_scripts,
            loaders,
            notices,
            programs,
            keep_shell,
            protected_copies,
            copies,
            config_edit,
        })
    }
    fn check_outputs(&self, config: &Config) -> Result<()> {
        if self.any() {
            config.write_runtime()?.config_lock_path()?;
        }
        let state = config.shine_dir();
        for path in self
            .files
            .iter()
            .map(|v| &v.0)
            .chain(self.loaders.iter().map(|v| &v.0))
            .chain(
                self.shell_scripts
                    .iter()
                    .filter(|_| !self.keep_shell)
                    .map(|v| &v.0),
            )
        {
            OutputPath::new(state, path)?;
        }
        if !self.copies.is_empty() {
            receipt::check_paths(config)?;
            for copy in &self.copies {
                receipt::removal_target(config, copy)?;
            }
        }
        if let Some((path, _, _)) = &self.config_edit {
            check_config_edit(config, path, cfg!(windows))?;
        }
        if self.any() {
            for path in LOCKS
                .iter()
                .map(|name| state.join(name))
                .chain([config.home_dir.join(".shine/sys-profile.lock")])
            {
                let lock = OutputPath::new(state, &path)?;
                crate::persist::check_lock_file(&lock.resolved, "lifecycle")?;
            }
        }
        Ok(())
    }

    fn display(&self) {
        if let Some(plan) = &self.sys_detach {
            for path in plan.paths() {
                println!("Detach Sys: {}", show(path));
            }
        }
        for (path, (_, remove)) in &self.programs.paths {
            println!(
                "Known program ({}): {}",
                if *remove { "remove" } else { "retain" },
                show(path)
            );
        }
        for warning in &self.programs.warnings {
            println!(
                "{}; check the path and retry before removing startup entries.",
                escape_controls(warning)
            );
        }
        if self.programs.last() {
            println!("Last known installation: detach recognizable Sys and Shell startup blocks.");
        } else {
            println!(
                "Retain shared startup blocks and scripts. A program remains or discovery is incomplete. After removing the last copy manually, review startup blocks manually."
            );
        }
        if self.keep_shell {
            println!("Retain Shell installation and its receipts for the preserved startup files.");
        }
        for notice in &self.notices {
            println!("{notice}");
        }
        for (p, _, _) in &self.loaders {
            println!("Detach Shine startup blocks: {}", show(p));
        }
        for (p, _) in &self.files {
            println!(
                "Remove installation state after managed cleanup: {}",
                show(p)
            );
        }
        if let Some((p, _, _)) = &self.config_edit {
            println!("Clear the recorded self_install_dest in {}", show(p));
        }
        for c in &self.copies {
            if self.protected_copies.contains(&c.path) {
                println!(
                    "Manual removal required for protected program: {}",
                    show(&c.path)
                );
            } else {
                println!("Remove self-installed copy last: {}", show(&c.path));
            }
        }
    }
    fn any(&self) -> bool {
        self.sys_detach.is_some()
            || !self.files.is_empty()
            || !self.loaders.is_empty()
            || !self.copies.is_empty()
    }
}

impl shine_core::runtime::SelfUninstallCheck<RealHost> for Cleanup {
    fn check<'a>(
        &'a self,
        runtime: &'a CoreRuntime<RealHost>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let config = Config::load_user_read_only().await?;
            self.check_outputs(&config)?;
            let os = sys::detect_os_id().await?;
            ensure!(
                !self.keep_shell
                    && std::path::absolute(config.shine_dir())? == runtime.context().shine_dir
                    && Self::capture(&config, runtime, &os).await? == *self,
                "shared Shell installation changed during review; retry self uninstall"
            );
            Ok(())
        })
    }
}

async fn registration_present(config: &Config) -> Result<bool> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    legacy_serve::has_registration(
        &RealHost,
        std::env::consts::OS,
        &config.home_dir,
        xdg.as_deref(),
    )
    .await
}

async fn legacy_present(config: &Config) -> Result<bool> {
    let os = std::env::consts::OS;
    if registration_present(config).await? {
        return Ok(true);
    }
    legacy_serve::has_native_service(&RealHost, os).await.context(
        "could not verify the legacy HTTP service; retry from a session with access to the user service manager",
    )
}

fn uses_default_service_scope(config: &Config) -> bool {
    let selected = config.shine_dir();
    let default = config.home_dir.join(".shine");
    // The default path can be absent. Other spellings need positive evidence
    // that they resolve to the same account directory.
    selected == default
        || matches!(
            (selected.canonicalize(), default.canonicalize()),
            (Ok(selected), Ok(default)) if selected == default
        )
}

fn program_handoff(current: &Path) {
    // Cargo owns its installation database. A PATH location alone is not provenance.
    let cargo_root = current
        .parent()
        .filter(|dir| dir.ends_with("bin"))
        .and_then(Path::parent);
    if let Some(root) = cargo_root
        && let Ok(Some(bytes)) = regular_bytes(&root.join(".crates.toml"))
        && let Ok(data) = toml::from_slice::<toml::Table>(&bytes)
        && data
            .get("v1")
            .and_then(toml::Value::as_table)
            .is_some_and(|v| {
                v.iter().any(|(key, bins)| {
                    key.starts_with("shine-cli ")
                        && bins.as_array().is_some_and(|a| {
                            a.iter()
                                .any(|b| b.as_str() == current.file_name().and_then(|p| p.to_str()))
                        })
                })
            })
    {
        println!(
            "Cargo owns {}. Finish with cargo uninstall --root <ROOT> shine-cli (ROOT: {}).",
            show(current),
            show(root)
        );
    } else {
        println!(
            "Program handoff: {} has no matching self-install receipt. Remove this copy through its original installation channel.",
            show(current)
        );
    }
}

// A service-manager result cannot be reconstructed from files. If an OS lock
// was contended, release the entire set before querying it again.
async fn final_locks(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    installation: &crate::lifecycle_plan::RuntimeDirectory,
) -> Result<(
    Vec<shine_core::runtime::PrivilegedOperationGuard>,
    crate::config::RuntimeWriteGuard,
)> {
    let locks = runtime.held_locks();
    for _ in 0..2 {
        installation.verify()?;
        ensure!(
            !legacy_present(config).await?,
            "legacy HTTP service changed; retry"
        );
        installation.verify()?;
        let mut guards = Vec::new();
        for name in LOCKS {
            let path = OutputPath::new(config.shine_dir(), &config.shine_dir().join(name))?;
            guards.push(locks.acquire(&RealHost, &path.resolved).await?);
            installation.verify()?;
            path.verify()?;
        }
        guards.push(runtime.lock_account_sys_profile().await?);
        let config_guard = installation.lock_config(locks).await?;
        installation.verify()?;
        locks.verify()?;
        if !locks.waited() {
            return Ok((guards, config_guard));
        }
    }
    bail!("installation busy during final cleanup; retry self uninstall")
}

pub async fn handle_self_uninstall(dry_run: bool, yes: bool) -> Result<()> {
    #[cfg(unix)]
    ensure!(
        std::env::var("SUDO_USER").map_or(true, |u| u == "root" || u.is_empty()),
        "run self uninstall as the installation user; domain operations request elevation separately"
    );
    // Point to the owning recovery command even if ordinary loading would fail.
    check_recovery(&Config::for_user_registry())?;
    let mut config = Config::load_user_read_only().await?;
    config.defer_shell_loaders = true;
    let runtime = core_runtime::from_config_for_cleanup(&config).await?;
    let os = sys::detect_os_id().await?;
    let installation =
        crate::lifecycle_plan::RuntimeDirectory::capture(config.shine_dir(), Default::default())?;
    let preview = Cleanup::capture(&config, &runtime, &os).await?;
    println!(
        "Shine uninstall · configuration {}",
        show(config.shine_dir())
    );
    println!(
        "Keep personal configuration, tasks, external presets, encryption identities and software installed by bootstrap."
    );
    println!(
        "Keep custom Sys profiles and unrecognized files. Only the listed installation state is collected."
    );
    let legacy = legacy_present(&config).await?;
    let separate_legacy_cleanup = legacy && !uses_default_service_scope(&config);
    if legacy && !separate_legacy_cleanup {
        println!("Stop and remove the retired Shine HTTP user service; keep its published files.");
    }
    preview.display();
    let work = inventory(&config, &runtime, &os, &BTreeSet::new(), preview.keep_shell).await?;
    let current = &preview.programs.current;
    let current_tracked = preview.programs.current_tracked;
    if !current_tracked && preview.protected_copies.is_empty() {
        program_handoff(current);
    }
    if !preview.protected_copies.is_empty() {
        println!(
            "Keep a separate copy of this Shine build. Have an administrator remove the listed protected program(s), then rerun self uninstall from the surviving copy as the installation user with the same configuration."
        );
        if !dry_run {
            bail!("protected program requires manual removal before cleanup");
        }
    }
    run_domains(&config, &installation, &runtime, &work, true, false).await?;
    #[cfg(windows)]
    if current_tracked {
        println!(
            "Windows needs the running executable to exit. Run self uninstall from another Shine copy with the same configuration."
        );
        if !dry_run {
            bail!("current program is a removal target; retry from another copy");
        }
    }
    if separate_legacy_cleanup {
        let hint = "legacy service is account-wide; verify and run shine clear serve separately";
        ensure!(dry_run, "{hint}");
        println!("{hint}");
    }
    if dry_run {
        if let Err(error) = preview.check_outputs(&config) {
            println!(
                "Cleanup blocked: {}",
                escape_controls(&format!("{error:#}"))
            );
        }
        return Ok(());
    }
    preview.check_outputs(&config)?;
    if legacy {
        legacy_serve::check_registration_output(config.shine_dir(), &config.home_dir)?;
    }
    installation.verify()?;
    let skipped = run_domains(&config, &installation, &runtime, &work, false, yes).await?;
    if !work.proxies.is_empty() {
        config = env::proxy::reload_after_removal(config, &work.proxies).await?;
        config.defer_shell_loaders = true;
    }
    if legacy {
        confirm_removal("Remove the displayed legacy service?", yes)?;
        legacy_serve::handle_uninstall().await?;
    }
    let runtime = core_runtime::from_config_for_cleanup(&config).await?;
    ensure!(
        !inventory(
            &config,
            &runtime,
            &os,
            &skipped,
            preview.keep_shell || work.shell
        )
        .await?
        .any(),
        "managed work remains; retry before removing the program"
    );
    ensure!(
        !legacy_present(&config).await?,
        "legacy HTTP service still present; run shine clear serve and retry"
    );
    let mut cleanup = Cleanup::capture(&config, &runtime, &os).await?;
    ensure!(
        preview.copies == cleanup.copies
            && preview.programs == cleanup.programs
            && preview.keep_shell == cleanup.keep_shell
            && (!work.shell || preview.shell_scripts == cleanup.shell_scripts)
            && cleanup.protected_copies.is_empty(),
        "program copies or shared Shell installation changed; retry self uninstall"
    );
    if cleanup.any() {
        cleanup.display();
        if work.shell {
            println!(
                "Remove the reviewed Shell installation and its empty receipt before detaching startup blocks."
            );
        }
        confirm_removal("Apply the displayed final cleanup?", yes)?;
        installation.verify()?;
        cleanup.check_outputs(&config)?;
        if work.shell {
            // Never tear down shared dependencies while the final decision is still pending.
            let reviewed = Cleanup::capture(&config, &runtime, &os).await?;
            ensure!(
                reviewed == cleanup,
                "installation changed during review; retry"
            );
            shells::uninstall_for_self_removal(&config, yes, Box::new(reviewed)).await?;
            // Only the reviewed script removals and an empty manifest are expected.
            cleanup.shell_scripts.clear();
            let path = config.shine_dir().join("shell-manifest.toml");
            let empty = shine_core::runtime::ShellManifest::default().encode()?;
            cleanup.files.retain(|(p, _)| *p != path);
            cleanup
                .files
                .push((path, shine_core::digest::sha256_hex(empty.as_bytes())));
        }
        // Prepare Env and the preset snapshot while Git can run. Retain the
        // exact inputs so the final locked inventory only performs local reads.
        installation.verify()?;
        let managed = match runtime.context().overlay_source {
            shine_core::runtime::OverlaySource::Managed(_) => {
                config.checked_presets_overlay_dir()?
            }
            _ => None,
        };
        let evidence = managed
            .map(crate::git_pull::local_source_evidence)
            .transpose()?;
        let (inputs, _) = crate::lifecycle_plan::local_config_check(&config).await?;
        let mut current_config = Config::load_user_read_only().await?;
        current_config.defer_shell_loaders = true;
        ensure!(
            current_config.shine_dir() == config.shine_dir()
                && current_config.config_inputs == config.config_inputs,
            "configuration changed during cleanup; retry"
        );
        let prepared = core_runtime::from_config_for_cleanup(&current_config).await?;
        ensure!(
            prepared.context().overlay_source == runtime.context().overlay_source,
            "overlay selection changed during cleanup; retry"
        );
        let runtime = prepared;
        let sources = core_runtime::LifecycleSources::prepared(&current_config, &runtime, true)?;
        let (_guards, config_guard) = final_locks(&current_config, &runtime, &installation).await?;
        let verify_installation = || -> Result<()> {
            installation.verify()?;
            // A switch from a manual overlay can create a journal while we wait.
            crate::git_pull::recovery::check_pending(current_config.shine_dir())?;
            config_guard.verify()
        };
        verify_installation()?;
        inputs.verify().await?;
        sources.verify_files().await?;
        ensure!(
            !inventory(&current_config, &runtime, &os, &skipped, cleanup.keep_shell)
                .await?
                .any()
                && Cleanup::capture(&current_config, &runtime, &os).await? == cleanup,
            "installation changed during review; retry"
        );
        ensure!(
            !registration_present(&current_config).await?,
            "legacy HTTP service changed; retry"
        );
        ensure!(
            runtime.secret_store()?.entries.is_empty(),
            "secret receipts remain; keep the fingerprint key"
        );
        inputs.verify().await?;
        ensure!(
            managed
                .map(crate::git_pull::local_source_evidence)
                .transpose()?
                == evidence,
            "managed checkout changed during cleanup; retry"
        );
        cleanup.check_outputs(&current_config)?;
        let state = current_config.shine_dir();
        if let Some(plan) = cleanup.sys_detach.take() {
            verify_installation()?;
            runtime.detach_sys_locked(plan).await?;
        }
        for (path, hash, text) in &cleanup.loaders {
            verify_installation()?;
            let output = OutputPath::new(state, path)?;
            verify_file(path, hash)?;
            rewrite_existing(output, text.as_bytes(), &config_guard, hash).await?;
        }
        for (path, hash) in &cleanup.files {
            verify_installation()?;
            let output = OutputPath::new(state, path)?;
            verify_file(path, hash)?;
            output.verify()?;
            std::fs::remove_file(&output.resolved)
                .with_context(|| format!("removing {}", show(path)))?;
        }
        if let Some((path, hash, text)) = &cleanup.config_edit {
            verify_installation()?;
            let guard = config_guard.bind(&current_config.config_target(path)?)?;
            let hash = hash.clone();
            guard
                .rewrite_existing(text.as_bytes().to_vec(), move |original| {
                    verify_file(original, &hash)
                })
                .await?;
        }
        verify_installation()?;
        receipt::remove(&config, &cleanup.copies)?;
    }
    if !current_tracked && cleanup.copies.is_empty() {
        bail!(
            "managed cleanup complete; program removal requires the installation channel shown above"
        );
    }
    if current_tracked {
        println!("Shine uninstall complete. Personal data retained.");
    } else {
        println!(
            "Recorded installation removed. The invoking copy remains at {}.",
            show(current)
        );
    }
    Ok(())
}

async fn rewrite_existing(
    output: OutputPath,
    bytes: &[u8],
    guard: &crate::config::RuntimeWriteGuard,
    hash: &str,
) -> Result<()> {
    let guard = guard.clone();
    let hash = hash.to_owned();
    crate::persist::rewrite_profile_checked(output, bytes.to_vec(), move |output| {
        guard.verify()?;
        crate::git_pull::recovery::check_pending(output.state())?;
        verify_file(&output.resolved, &hash)
    })
    .await
}

fn verify_file(path: &Path, hash: &str) -> Result<()> {
    ensure!(
        regular_bytes(path)?.is_some_and(|b| shine_core::digest::sha256_hex(&b) == hash),
        "{} changed during cleanup; retry",
        show(path)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[derive(Clone, Copy)]
    enum DuringRewrite {
        Edit,
        ReplaceLock,
        Cancel,
    }

    fn queued_startup_rewrite(change: DuringRewrite) {
        use shine_core::runtime::{HeldLocks, RealHost};
        use std::fs;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let root = crate::test_support::make_temp_dir("shine-startup").await;
                let config = super::Config::new_for_test(&root);
                let path = root.join(".profile");
                fs::write(&path, b"original").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
                }
                let account = root.join("sys-profile.lock");
                let held = HeldLocks::default();
                let outer = held.acquire(&RealHost, &account).await.unwrap();
                let guard = config
                    .write_runtime()
                    .unwrap()
                    .lock_config(&held)
                    .await
                    .unwrap();
                let output = super::OutputPath::new(&root, &path).unwrap();
                let hash = shine_core::digest::sha256_hex(b"original");
                guard.verify().unwrap();
                super::verify_file(&path, &hash).unwrap();
                let (release, wait) = std::sync::mpsc::channel();
                let blocker = tokio::task::spawn_blocking(move || {
                    let _ = wait.recv();
                });
                let mut pending =
                    Box::pin(super::rewrite_existing(output, b"clean", &guard, &hash));
                std::future::poll_fn(|cx| {
                    assert!(pending.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                match change {
                    DuringRewrite::Edit => fs::write(&path, b"edited").unwrap(),
                    DuringRewrite::ReplaceLock => {
                        fs::rename(&account, root.join("old.lock")).unwrap();
                        fs::write(&account, "").unwrap();
                    }
                    DuringRewrite::Cancel => {
                        drop(pending);
                        drop((guard, outer));
                        let probes = [account, root.join("config-write.lock")]
                            .map(|p| fs::File::options().write(true).open(p).unwrap());
                        let queued = probes.each_ref().map(fs::File::try_lock);
                        release.send(()).unwrap();
                        blocker.await.unwrap();
                        tokio::task::spawn_blocking(|| ()).await.unwrap();
                        for (probe, result) in probes.into_iter().zip(queued) {
                            assert!(matches!(result, Err(fs::TryLockError::WouldBlock)));
                            probe.try_lock().unwrap();
                        }
                        assert_eq!(fs::read(&path).unwrap(), b"clean");
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            assert_eq!(
                                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                                0o640
                            );
                        }
                        fs::remove_dir_all(root).unwrap();
                        return;
                    }
                }
                release.send(()).unwrap();
                blocker.await.unwrap();
                let result = pending.await;
                let (expected, message) = match change {
                    DuringRewrite::Edit => ("edited", "changed during cleanup"),
                    DuringRewrite::ReplaceLock => ("original", "lock changed"),
                    DuringRewrite::Cancel => unreachable!(),
                };
                assert_eq!(fs::read_to_string(path).unwrap(), expected, "{result:?}");
                assert!(format!("{:#}", result.unwrap_err()).contains(message));
                drop((outer, guard));
                fs::remove_dir_all(root).unwrap();
            });
    }

    #[test]
    fn f16_startup_rewrite_rechecks_original() {
        queued_startup_rewrite(DuringRewrite::Edit);
    }

    #[test]
    fn f16_startup_rewrite_rechecks_account_lock() {
        queued_startup_rewrite(DuringRewrite::ReplaceLock);
    }

    #[test]
    fn f16_startup_rewrite_keeps_locks_after_cancel() {
        queued_startup_rewrite(DuringRewrite::Cancel);
    }

    #[tokio::test]
    async fn f16_windows_config_cleanup_rejects_extra_links_during_preflight() {
        let dir = crate::test_support::make_temp_dir("shine-config-links").await;
        let config = super::Config::new_for_test(&dir);
        let path = config.global_config_path();
        let alias = dir.join("alias");
        let original = "self_install_dest='program/shine.exe'\n";
        std::fs::write(&path, original).unwrap();
        super::check_config_edit(&config, &path, true).unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        super::check_config_edit(&config, &path, false).unwrap();
        let error = super::check_config_edit(&config, &path, true).unwrap_err();
        assert!(format!("{error:#}").contains("hard link"));
        assert_eq!(std::fs::read_to_string(alias).unwrap(), original);
        assert!(!dir.join("config-write.lock").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rewriting_profile_preserves_owner_group_and_dacl() {
        let dir = crate::test_support::make_temp_dir("shine-self-profile-acl").await;
        let path = dir.join("profile.ps1");
        std::fs::write(&path, b"# profile").unwrap();
        let security = |script: &str| {
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env_remove("PSModulePath")
                .env("SHINE_FIXTURE_PROFILE", &path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            out.stdout
        };
        security(
            "$ErrorActionPreference='Stop'; $a=Get-Acl -LiteralPath $env:SHINE_FIXTURE_PROFILE; $a.SetAccessRuleProtection($true,$true); Set-Acl -LiteralPath $env:SHINE_FIXTURE_PROFILE -AclObject $a",
        );
        let query = "(Get-Acl -LiteralPath $env:SHINE_FIXTURE_PROFILE).Sddl";
        let before = security(query);
        let stream = dir.join("profile.ps1:personal");
        std::fs::write(&stream, b"stream").unwrap();
        let guard = crate::config::lock_runtime(&dir).await.unwrap();
        super::rewrite_existing(
            super::OutputPath::new(&dir, &path).unwrap(),
            b"# retained",
            &guard,
            &shine_core::digest::sha256_hex(b"# profile"),
        )
        .await
        .unwrap();
        drop(guard);
        assert_eq!(std::fs::read(&path).unwrap(), b"# retained");
        assert_eq!(security(query), before);
        assert_eq!(std::fs::read(&stream).unwrap(), b"stream");
        let rollback = dir.join("rollback");
        std::fs::rename(&path, &rollback).unwrap();
        crate::persist::write_profile_like(&path, b"# reconciled", &rollback)
            .await
            .unwrap();
        assert_eq!(security(query), before);
        assert_eq!(std::fs::read(&stream).unwrap(), b"stream");
        assert_eq!(std::fs::read(&rollback).unwrap(), b"# retained");
        assert_eq!(
            std::fs::read(dir.join("rollback:personal")).unwrap(),
            b"stream"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detach_only_exact_sys_loader_and_preserve_surrounding_bytes() {
        let block = "# >>> shine ubuntu sys pre >>>\r\nshine_ubuntu_sys_profile=\"$HOME/.shine/profile/ubuntu-sys.pre.sh\"\r\nif [[ -f \"$shine_ubuntu_sys_profile\" ]]; then\r\n  SHINE_UBUNTU_SYS_SHELL=\"bash\"\r\n  source \"$shine_ubuntu_sys_profile\"\r\nfi\r\n# <<< shine ubuntu sys pre <<<\r\n";
        let text = format!("\u{feff}{block}\r\nuser command\r\n");
        assert_eq!(
            shine_core::runtime::detach_sys_loader(&text, "ubuntu", Some("bash"))
                .unwrap()
                .unwrap(),
            "\u{feff}\r\nuser command\r\n"
        );
        for invalid in [
            text.replace("source ", "exec "),
            text.replace("sys pre <<<", "other <<<"),
            format!("{block}{block}"),
        ] {
            assert!(
                shine_core::runtime::detach_sys_loader(&invalid, "ubuntu", Some("bash")).is_err()
            );
        }
        assert!(
            shine_core::runtime::detach_sys_loader("user content", "ubuntu", Some("bash"))
                .unwrap()
                .is_none()
        );
    }
}
