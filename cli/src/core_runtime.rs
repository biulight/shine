//! CLI assembly adapter for the frontend-neutral Core runtime.
//!
//! `rust-embed` and CLI configuration stay in this crate. Shared bootstrap
//! discovers external/overlay trees through the host port; every input used by
//! domain logic is captured before `CoreRuntime` is constructed.

use crate::config::Config;
use anyhow::{Context, Result};
use directories::BaseDirs;
use shine_core::runtime::{
    CoreRuntime, MissingPresetRoots, OverlaySource, PresetSnapshot, PresetSnapshotRequest,
    PresetSnapshotSource, PresetSourceKind, RealHost, RuntimeContext, RuntimePlatform,
    capture_embedded_preset_snapshot, capture_lifecycle_preset_snapshot,
};

pub(crate) type ConfiguredFrontend = shine_core::frontend::FrontendService<RealHost>;

pub(crate) async fn installed_app_categories(service: &ConfiguredFrontend) -> Result<Vec<String>> {
    use shine_core::frontend::{CapabilityKindV1, FrontendServiceError, InventoryRequest};
    let report = service
        .inventory(InventoryRequest::for_kind(CapabilityKindV1::App).installed_only())
        .await
        .map_err(FrontendServiceError::into_source)?;
    Ok(installed_app_categories_from_inventory(&report))
}

pub(crate) fn installed_app_categories_from_inventory(
    report: &shine_core::frontend::InventoryReportV1,
) -> Vec<String> {
    report
        .items
        .iter()
        .filter(|item| item.installed)
        .filter_map(|item| item.target.strip_prefix("app/").map(str::to_string))
        .collect()
}

pub(crate) async fn inspect_app_files(
    service: &mut ConfiguredFrontend,
    categories: Vec<String>,
    run_generators: bool,
) -> Result<Vec<shine_core::runtime::AppFileInspection>> {
    // CLI callers select explicit categories. Core interprets an empty list as the entire catalog.
    if categories.is_empty() {
        return Ok(Vec::new());
    }
    let inspection = if run_generators {
        let store = crate::trust::load_store_in(&service.runtime().context().shine_dir).await?;
        service.replace_persistent_trust_grants(store.grants);
        service
            .inspect_apps_with_options(
                shine_core::runtime::AppInspectionOptions {
                    categories,
                    run_generators,
                },
                &mut shine_core::runtime::NullObserver,
            )
            .await
    } else {
        service.inspect_apps(categories).await
    };
    Ok(inspection
        .map_err(shine_core::frontend::FrontendServiceError::into_source)?
        .files)
}

pub(crate) async fn frontend_from_config(config: &Config) -> Result<ConfiguredFrontend> {
    frontend_with_overlay(config, config.checked_presets_overlay_dir()?).await
}

pub(crate) async fn frontend_with_overlay(
    config: &Config,
    overlay: Option<&std::path::Path>,
) -> Result<ConfiguredFrontend> {
    let runtime = from_config_with_preset_mode(
        config,
        config.is_external_presets,
        overlay,
        configured_roots(config),
    )
    .await?;
    Ok(observing_frontend(config, runtime))
}

pub(crate) async fn inventory_frontend(
    config: &Config,
    overlay: Option<&std::path::Path>,
) -> Result<ConfiguredFrontend> {
    let runtime = from_config_with_preset_mode(
        config,
        config.is_external_presets,
        overlay,
        MissingPresetRoots::Allow,
    )
    .await?;
    Ok(observing_frontend(config, runtime))
}

fn configured_roots(config: &Config) -> MissingPresetRoots {
    if config.allow_missing_presets_root {
        MissingPresetRoots::AllowBaseOnly
    } else {
        MissingPresetRoots::Reject
    }
}

fn observing_frontend(config: &Config, runtime: CoreRuntime<RealHost>) -> ConfiguredFrontend {
    ConfiguredFrontend::new(runtime.with_secret_file_observer(std::sync::Arc::new(
        crate::apps::secret_files::Provider::new(config.clone()),
    )))
}

pub(crate) async fn from_config(config: &Config) -> Result<CoreRuntime<RealHost>> {
    from_config_with_root_policy(config, configured_roots(config)).await
}

pub(crate) async fn account_runtime(config: &Config) -> Result<CoreRuntime<RealHost>> {
    let mut context = RuntimeContext::isolated(
        std::path::absolute(&config.home_dir)?,
        std::path::absolute(config.shine_dir())?,
        std::path::absolute(config.presets_dir())?,
        std::path::absolute(config.bin_dir())?,
        RuntimePlatform::current(),
    );
    context.shell = match context.platform {
        RuntimePlatform::Macos => shine_core::runtime::ShellType::Zsh,
        RuntimePlatform::Windows => shine_core::runtime::ShellType::PowerShell,
        _ => shine_core::runtime::ShellType::Bash,
    };
    Ok(CoreRuntime::new(
        RealHost,
        context,
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    ))
}

/// Historical removal and journal recovery have no preset code or desired state.
pub(crate) async fn sys_records(config: &Config) -> Result<CoreRuntime<RealHost>> {
    let context = context_from_config(
        config,
        config.is_external_presets,
        config.checked_presets_overlay_dir()?,
    )
    .await?;
    Ok(CoreRuntime::new(
        RealHost,
        context,
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    )
    .with_secret_file_observer(std::sync::Arc::new(
        crate::apps::secret_files::Provider::new(config.clone()),
    )))
}

pub(crate) async fn from_config_for_cleanup(config: &Config) -> Result<CoreRuntime<RealHost>> {
    from_config_with_root_policy(config, MissingPresetRoots::Allow).await
}

async fn from_config_with_root_policy(
    config: &Config,
    missing: MissingPresetRoots,
) -> Result<CoreRuntime<RealHost>> {
    let runtime = from_config_with_preset_mode(
        config,
        config.is_external_presets,
        config.checked_presets_overlay_dir()?,
        missing,
    )
    .await?;
    Ok(runtime.with_secret_file_provider(std::sync::Arc::new(
        crate::apps::secret_files::Provider::new(config.clone()),
    )))
}

pub(crate) async fn from_installed_presets(config: &Config) -> Result<CoreRuntime<RealHost>> {
    from_config_with_preset_mode(
        config,
        true,
        config.checked_presets_overlay_dir()?,
        MissingPresetRoots::Allow,
    )
    .await
}

pub(crate) async fn for_shell_catalog(
    config: &Config,
    overlay: Option<&std::path::Path>,
) -> Result<CoreRuntime<RealHost>> {
    if !config.is_external_presets && overlay.is_none() {
        return Ok(embedded_shell_catalog(
            RuntimePlatform::current(),
            config.shell_type,
        ));
    }
    from_config_with_preset_mode(
        config,
        config.is_external_presets,
        overlay,
        configured_roots(config),
    )
    .await
}

async fn from_config_with_preset_mode(
    config: &Config,
    is_external_presets: bool,
    overlay: Option<&std::path::Path>,
    missing: MissingPresetRoots,
) -> Result<CoreRuntime<RealHost>> {
    let mut context = context_from_config(config, is_external_presets, overlay).await?;
    let (snapshot, source) = capture_source(
        config.shine_dir(),
        config
            .active_overlay_git_source()
            .map(|(url, branch, _)| (url, branch)),
        &context.presets_dir,
        is_external_presets,
        context.overlay_dir.as_deref(),
        missing,
    )
    .await?;
    source.bind(&mut context);
    bind_code_sources(config, &mut context, &snapshot).await?;
    Ok(CoreRuntime::new(RealHost, context, snapshot))
}

async fn overlay_source(
    git: Option<(&str, Option<&str>)>,
    overlay: Option<&std::path::Path>,
    missing: MissingPresetRoots,
) -> Result<OverlaySource> {
    let (Some((url, branch)), Some(dir)) = (git, overlay) else {
        return Ok(OverlaySource::Local);
    };
    // Inventory and cleanup may need the installed receipts of a retired source.
    match crate::git_pull::selected_source(url, branch, dir).await {
        Err(_) if missing == MissingPresetRoots::Allow => Ok(OverlaySource::Unverified),
        result => result,
    }
}

#[derive(PartialEq, Eq)]
struct CodeSources {
    overlay: OverlaySource,
    roots: std::collections::BTreeMap<PresetSourceKind, std::path::PathBuf>,
}

impl CodeSources {
    fn bind(&self, context: &mut RuntimeContext) {
        context.overlay_source = self.overlay;
        context.development_roots = Some(self.roots.clone());
    }
}

async fn capture_source(
    state: &std::path::Path,
    git: Option<(&str, Option<&str>)>,
    presets_dir: &std::path::Path,
    external: bool,
    overlay: Option<&std::path::Path>,
    missing: MissingPresetRoots,
) -> Result<(PresetSnapshot, CodeSources)> {
    let sources = || async {
        crate::git_pull::recovery::check_pending(state)?;
        let binding = overlay_source(git, overlay, missing).await?;
        let manual_root = |path: &std::path::Path| {
            crate::persist::check_output_directory(state, path, std::iter::empty())
        };
        let mut roots = std::collections::BTreeMap::new();
        // A detached mirror can be inspected like a local directory, but its
        // name can be reused by a different checkout without user intervention.
        if external && let Ok(root) = manual_root(presets_dir) {
            roots.insert(PresetSourceKind::External, root);
        }
        if let Some(path) = overlay {
            match binding {
                OverlaySource::Managed(_) => {
                    roots.insert(PresetSourceKind::Overlay, std::fs::canonicalize(path)?);
                }
                OverlaySource::Local => {
                    if let Ok(root) = manual_root(path) {
                        roots.insert(PresetSourceKind::Overlay, root);
                    }
                }
                OverlaySource::Unverified => {}
            }
        }
        Ok::<_, anyhow::Error>(CodeSources {
            overlay: binding,
            roots,
        })
    };
    let files = capture_files(presets_dir, external, overlay, missing);
    capture_verified(sources, files).await
}

async fn capture_verified<F: Future<Output = Result<CodeSources>>>(
    sources: impl Fn() -> F,
    files: impl Future<Output = Result<PresetSnapshot>>,
) -> Result<(PresetSnapshot, CodeSources)> {
    let before = sources().await?;
    let snapshot = files.await?;
    anyhow::ensure!(
        before == sources().await?,
        "preset source changed while capturing presets"
    );
    Ok((snapshot, before))
}

async fn capture_files(
    presets_dir: &std::path::Path,
    external: bool,
    overlay: Option<&std::path::Path>,
    missing: MissingPresetRoots,
) -> Result<PresetSnapshot> {
    let source = if external {
        PresetSnapshotSource::External(presets_dir.to_owned())
    } else {
        PresetSnapshotSource::Embedded(embedded_preset_files())
    };
    capture_lifecycle_preset_snapshot(
        PresetSnapshotRequest {
            source,
            overlay_root: overlay.map(ToOwned::to_owned),
        },
        missing,
    )
    .await
}

/// Re-observe precisely the inputs used by capture_context and the effective
/// preset digest. Never install a fresh snapshot or new grants into this operation.
pub(crate) struct LifecycleSources {
    state: std::path::PathBuf,
    base: std::path::PathBuf,
    external: bool,
    overlay: Option<std::path::PathBuf>,
    git: Option<(String, Option<String>)>,
    missing: MissingPresetRoots,
    source: CodeSources,
    digest: shine_core::plan::SnapshotDigestV1,
}

impl LifecycleSources {
    pub(crate) fn prepared(
        config: &Config,
        runtime: &CoreRuntime<RealHost>,
        cleanup: bool,
    ) -> Result<Self> {
        let context = runtime.context();
        Ok(Self {
            state: context.shine_dir.clone(),
            base: context.presets_dir.clone(),
            external: context.is_external_presets,
            overlay: context.overlay_dir.clone(),
            git: config
                .active_overlay_git_source()
                .map(|(url, branch, _)| (url.to_owned(), branch.map(str::to_owned))),
            missing: if cleanup {
                MissingPresetRoots::Allow
            } else {
                configured_roots(config)
            },
            source: CodeSources {
                overlay: context.overlay_source,
                roots: context
                    .development_roots
                    .clone()
                    .context("missing prepared preset roots")?,
            },
            digest: runtime.presets().lifecycle_digest_v1()?,
        })
    }

    // Self-uninstall checks the selected roots and local Git evidence separately.
    pub(crate) async fn verify_files(&self) -> Result<()> {
        if self.external || self.overlay.is_some() {
            let snapshot = capture_files(
                &self.base,
                self.external,
                self.overlay.as_deref(),
                self.missing,
            )
            .await?;
            anyhow::ensure!(
                snapshot.lifecycle_digest_v1()? == self.digest,
                "preset files changed after review; retry self uninstall"
            );
        }
        Ok(())
    }

    pub(crate) async fn verify(&self) -> Result<()> {
        if self.external || self.overlay.is_some() {
            let (snapshot, source) = capture_source(
                &self.state,
                self.git
                    .as_ref()
                    .map(|(url, branch)| (url.as_str(), branch.as_deref())),
                &self.base,
                self.external,
                self.overlay.as_deref(),
                self.missing,
            )
            .await?;
            anyhow::ensure!(
                source == self.source && snapshot.lifecycle_digest_v1()? == self.digest,
                "preset source changed after review; retry the command"
            );
        }
        Ok(())
    }
}

/// The compatibility report precedes trust loading; carry its exact source into the query phase.
pub(crate) struct UpdatePresets {
    source: CodeSources,
    pub(crate) snapshot: PresetSnapshot,
    pub(crate) overlay: Option<std::path::PathBuf>,
    pub(crate) managed_roots: Vec<std::path::PathBuf>,
}

impl UpdatePresets {
    pub(crate) async fn capture(config: &Config) -> Result<Self> {
        let overlay = config
            .checked_presets_overlay_dir()?
            .map(std::path::absolute)
            .transpose()?;
        let base = std::path::absolute(config.presets_dir())?;
        let mut managed_roots = Vec::new();
        if let Some((_, _, mirror)) = config.overlay_git_source() {
            use crate::preset_migration::canonical_source_root;
            let mirror = canonical_source_root(std::path::absolute(mirror)?).await?;
            // Preserve the lexical origins used by status and development trust.
            // Express mirror ownership in each captured root's path namespace.
            for selected in overlay
                .iter()
                .chain(config.is_external_presets.then_some(&base))
            {
                let resolved = canonical_source_root(selected.clone()).await?;
                if resolved.starts_with(&mirror) {
                    managed_roots.push(selected.clone());
                } else if let Ok(relative) = mirror.strip_prefix(&resolved) {
                    managed_roots.push(selected.join(relative));
                }
            }
            managed_roots.push(mirror);
        }
        let (snapshot, source) = capture_source(
            config.shine_dir(),
            config
                .active_overlay_git_source()
                .map(|(url, branch, _)| (url, branch)),
            &base,
            config.is_external_presets,
            overlay.as_deref(),
            configured_roots(config),
        )
        .await?;
        Ok(Self {
            source,
            snapshot,
            overlay,
            managed_roots,
        })
    }

    pub(crate) async fn frontend(&self, config: &Config) -> Result<ConfiguredFrontend> {
        let mut context =
            context_from_config(config, config.is_external_presets, self.overlay.as_deref())
                .await?;
        self.source.bind(&mut context);
        bind_code_sources(config, &mut context, &self.snapshot).await?;
        Ok(observing_frontend(
            config,
            CoreRuntime::new(RealHost, context, self.snapshot.clone()),
        ))
    }
}

async fn bind_code_sources(
    config: &Config,
    context: &mut RuntimeContext,
    snapshot: &PresetSnapshot,
) -> Result<()> {
    if !config.allow_missing_presets_root {
        return Ok(());
    }
    // App cache copies don't have physical receipts. Use the distribution's
    // category names, including edited or partial copies. A retired Shell
    // category can also be recognized by a receipt for a state-local script.
    let categories = context
        .implicit_cache_categories
        .get_or_insert_with(Default::default);
    for path in crate::presets::embedded_asset_paths("") {
        if let Some((domain, tail)) = path.split_once('/')
            && matches!(domain, "app" | "shell")
            && let Some((category, _)) = tail.split_once('/')
            && snapshot.contains_category(domain, category)
        {
            categories.insert(format!("{domain}/{category}"));
        }
    }
    if snapshot.paths().any(|p| p.starts_with("shell/")) {
        let manifest =
            shine_core::runtime::ShellManifest::load(&RealHost, &context.shine_dir).await?;
        let base = crate::persist::resolve_output_directory(&context.presets_dir)?;
        for entry in manifest.entries {
            if entry.mode == shine_core::runtime::ExternalShellMode::Snapshot
                && (entry.source_path.starts_with(&context.presets_dir)
                    || entry.source_path.parent().is_some_and(|p| {
                        crate::persist::resolve_output_directory(p)
                            .is_ok_and(|dir| dir.starts_with(&base))
                    }))
            {
                categories.insert(format!("shell/{}", entry.category));
            }
        }
    }
    Ok(())
}

async fn context_from_config(
    config: &Config,
    is_external_presets: bool,
    overlay: Option<&std::path::Path>,
) -> Result<RuntimeContext> {
    let bases = BaseDirs::new().context("resolving platform runtime directories")?;
    // Resolve lexical paths before any child changes its working directory.
    // Do not canonicalize: missing paths and symlink dispatch identities are valid.
    let absolute = |path: &std::path::Path| {
        std::path::absolute(path).context("resolving absolute runtime path")
    };
    let presets_dir = absolute(config.presets_dir())?;
    let overlay_root = overlay.map(absolute).transpose()?;
    let shine_dir = absolute(config.shine_dir())?;
    let launcher_root = shine_dir
        .components()
        .any(|c| c == std::path::Component::ParentDir)
        .then(|| crate::persist::resolve_output_directory(&shine_dir))
        .transpose()?;
    Ok(RuntimeContext {
        launcher_root,
        home_dir: absolute(&config.home_dir)?,
        shine_dir,
        presets_dir,
        bin_dir: absolute(config.bin_dir())?,
        cache_dir: bases.cache_dir().to_path_buf(),
        data_dir: bases.data_dir().to_path_buf(),
        app_default_dest_root: absolute(&config.app_default_dest_root())?,
        overlay_dir: overlay_root,
        platform: RuntimePlatform::current(),
        shell: config.shell_type,
        shell_config_paths: if config.defer_shell_loaders {
            Vec::new()
        } else {
            crate::shells::shell_config_paths_for_core(&config.shell_type, &config.home_dir)?
                .iter()
                .map(|path| absolute(path))
                .collect::<Result<Vec<_>>>()?
        },
        self_uninstall_shell_profiles: config.defer_shell_loaders,
        external_shell_mode: config.external_shell_mode,
        is_external_presets,
        implicit_cache_categories: Default::default(),
        overlay_source: OverlaySource::Local,
        development_roots: None,
        trust_grants: crate::trust::load_store(config).await?.grants,
        linux_split_dns_ready: systemd_resolved_stub_active(),
        running_as_admin: !RealHost::needs_unix_elevation(),
        captured_unix_time: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        env: config.env.clone(),
        path_env: std::env::var("PATH").ok(),
        proxy_env: proxy_env(&config.env),
    })
}

/// Defer configured runtime inputs, including trust, until after the pristine Shell section.
pub(crate) async fn into_configured_catalog(
    config: &Config,
    catalog: CoreRuntime<RealHost>,
) -> Result<CoreRuntime<RealHost>> {
    if catalog.context().is_external_presets || catalog.context().overlay_dir.is_some() {
        return Ok(catalog);
    }
    let context = context_from_config(config, false, None).await?;
    Ok(CoreRuntime::new(RealHost, context, catalog.into_presets()))
}

pub(crate) fn from_embedded_presets() -> CoreRuntime<RealHost> {
    from_embedded_presets_for_platform(RuntimePlatform::current())
}

pub(crate) fn from_embedded_presets_for_platform(
    platform: RuntimePlatform,
) -> CoreRuntime<RealHost> {
    let shell = if platform == RuntimePlatform::Windows {
        shine_core::runtime::ShellType::PowerShell
    } else {
        shine_core::runtime::ShellType::Zsh
    };
    embedded_shell_catalog(platform, shell)
}

fn embedded_shell_catalog(
    platform: RuntimePlatform,
    shell: shine_core::runtime::ShellType,
) -> CoreRuntime<RealHost> {
    let snapshot = capture_embedded_preset_snapshot(embedded_preset_files());
    let root = std::path::PathBuf::from(".shine-core-embedded");
    let mut context = RuntimeContext::isolated(
        root.join("home"),
        root.join("home/.shine"),
        root.join("presets"),
        root.join("home/.shine/bin"),
        platform,
    );
    context.shell = shell;
    context.shell_config_paths =
        crate::shells::shell_config_paths_for_core(&context.shell, &context.home_dir)
            .expect("built-in shell config paths");
    CoreRuntime::new(RealHost, context, snapshot)
}

fn systemd_resolved_stub_active() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    std::fs::read_to_string("/run/systemd/resolve/stub-resolv.conf")
        .map(|content| {
            content
                .lines()
                .any(|line| line.trim_start().starts_with("nameserver 127.0.0.53"))
        })
        .unwrap_or(true)
}

pub(crate) fn embedded_preset_files() -> Vec<(String, Vec<u8>)> {
    crate::presets::embedded_asset_paths("")
        .into_iter()
        .filter_map(|logical| {
            crate::presets::read_embedded_asset_bytes(&logical).map(|bytes| (logical, bytes))
        })
        .collect()
}

fn proxy_env(
    env: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"]
        .into_iter()
        .filter_map(|key| env.get(key).map(|value| (key.to_string(), value.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shine_core::runtime::{PlanningInputVersions, SysBootstrapPlanRequest};

    #[tokio::test]
    async fn capture_rejects_a_managed_source_switch_even_with_identical_files() {
        use shine_core::plan::SnapshotDigestV1;

        let managed = |id: &str| OverlaySource::Managed(SnapshotDigestV1::builder(id).finish());
        for changed in [managed("second"), OverlaySource::Unverified] {
            let overlay = std::cell::Cell::new(managed("first"));
            let sources = || async {
                Ok(CodeSources {
                    overlay: overlay.get(),
                    roots: Default::default(),
                })
            };
            let files = async {
                overlay.set(changed);
                Ok(PresetSnapshot::builder(PresetSourceKind::External).build())
            };
            let result = capture_verified(sources, files).await;
            assert!(
                matches!(result, Err(e) if e.to_string() == "preset source changed while capturing presets")
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runtime_admin_identity_follows_effective_uid_without_login_environment() {
        let _guard = crate::test_support::env_lock();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let config = Config::new_for_test(&root);
        let is_root = unsafe { libc::geteuid() } == 0;
        for login in [None, Some(if is_root { "ordinary" } else { "root" })] {
            // SAFETY: the shared environment guard serializes and restores test mutations.
            unsafe {
                match login {
                    Some(value) => std::env::set_var("USER", value),
                    None => std::env::remove_var("USER"),
                }
            }
            let context = context_from_config(&config, false, None).await.unwrap();
            assert_eq!(context.running_as_admin, is_root);
        }
    }

    #[tokio::test]
    async fn runtime_captures_resolved_environment_once_without_initializing_state() {
        let root =
            std::env::temp_dir().join(format!("shine-captured-env-{}", uuid::Uuid::new_v4()));
        let mut config = Config::new_for_test(&root);
        config.env.insert("PLAIN".into(), "resolved-value".into());
        config
            .env
            .insert("TOKEN_SECRET".into(), "captured-ciphertext".into());
        let runtime = from_config(&config).await.unwrap();
        assert_eq!(runtime.context().env, config.env);
        config.env.insert("PLAIN".into(), "later-edit".into());
        assert_eq!(runtime.context().env["PLAIN"], "resolved-value");
        assert_eq!(runtime.context().env["TOKEN_SECRET"], "captured-ciphertext");
        assert!(
            !root.exists(),
            "runtime assembly must not initialize config or presets"
        );
    }

    #[tokio::test]
    async fn live_overlay_readers_do_not_change_captured_runtime_or_review_authority() {
        use crate::presets::PresetAssetReader;
        use shine_core::lifecycle::LifecycleOperation;
        use shine_core::plan::{PlanApprovalError, PlanApprovalV1};
        use shine_core::runtime::AppPlanRequest;

        let root =
            std::env::temp_dir().join(format!("shine-overlay-runtime-{}", uuid::Uuid::new_v4()));
        let source = "app/cross-review/config.txt";
        let mut configs = Vec::new();
        for label in ["a", "b"] {
            let mut config = Config::new_for_test(&root.join(label));
            let overlay = root.join(format!("overlay-{label}"));
            let category = overlay.join("app/cross-review");
            std::fs::create_dir_all(&category).unwrap();
            std::fs::write(category.join("shine.toml"),
                "metadata_schema_version = 2\ndest = '~/.config/cross-review'\n[permissions]\nschema_version = 1\nenvironment = [{ name = 'VALUE', sensitivity = 'plain' }]\n[[files]]\nsource = 'config.txt'\ntransforms = ['template']\n").unwrap();
            std::fs::write(category.join("config.txt"), format!("{label} @@VALUE@@")).unwrap();
            config.presets_overlay_dir_override = Some(overlay);
            config.env.insert("VALUE".into(), label.into());
            configs.push(config);
        }
        let captured_a = from_config(&configs[0]).await.unwrap();
        let captured_b = from_config(&configs[1]).await.unwrap();
        let reader_a = PresetAssetReader::new(configs[0].active_presets_overlay_dir());
        let reader_b = PresetAssetReader::new(configs[1].active_presets_overlay_dir());
        assert_eq!(reader_a.read_asset_bytes(source).unwrap(), b"a @@VALUE@@");
        assert_eq!(reader_b.read_asset_bytes(source).unwrap(), b"b @@VALUE@@");
        assert_eq!(captured_a.presets().get(source).unwrap(), b"a @@VALUE@@");
        assert_eq!(captured_b.presets().get(source).unwrap(), b"b @@VALUE@@");
        let request = AppPlanRequest {
            operation: LifecycleOperation::Install,
            target: Some("cross-review".into()),
            force: false,
            purge: false,
            prune_stale: false,
            adopt_json_keys: Default::default(),
            input_versions: PlanningInputVersions::default(),
        };
        let reviewed = captured_a.plan_apps(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&reviewed).unwrap();
        std::fs::write(
            configs[0]
                .active_presets_overlay_dir()
                .unwrap()
                .join(source),
            b"changed @@VALUE@@",
        )
        .unwrap();
        assert_eq!(
            reader_a.read_asset_bytes(source).unwrap(),
            b"changed @@VALUE@@"
        );
        assert_eq!(reader_b.read_asset_bytes(source).unwrap(), b"b @@VALUE@@");
        let fresh_a = from_config(&configs[0]).await.unwrap();
        configs[0].env.insert("VALUE".into(), "later".into());
        assert_eq!(captured_a.context().env["VALUE"], "a");
        assert_eq!(captured_b.context().env["VALUE"], "b");
        assert_eq!(fresh_a.context().env["VALUE"], "a");
        assert_eq!(captured_a.presets().get(source).unwrap(), b"a @@VALUE@@");
        assert_eq!(fresh_a.presets().get(source).unwrap(), b"changed @@VALUE@@");
        assert!(
            approval
                .validate(&captured_a.plan_apps(request.clone()).await.unwrap())
                .is_ok()
        );
        assert_eq!(
            approval.validate(&fresh_a.plan_apps(request).await.unwrap()),
            Err(PlanApprovalError::PlanChanged)
        );
        for config in &configs {
            assert!(
                !config.shine_dir().exists(),
                "capture and planning must not initialize state"
            );
            assert!(!config.home_dir.join(".config/cross-review").exists());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn bootstrap_proxy_override_is_bound_to_review_without_mutating_config_env() {
        let runtime = from_embedded_presets_for_platform(RuntimePlatform::Linux);
        let env = runtime.context().env.clone();
        let runtime = runtime.with_proxy_env(std::collections::BTreeMap::from([(
            "HTTPS_PROXY".into(),
            "http://localhost:8111".into(),
        )]));
        let request = SysBootstrapPlanRequest {
            os_id: "ubuntu".into(),
            item_ids: vec!["rust".into()],
            sys_shell: "zsh".into(),
            input_versions: PlanningInputVersions::default(),
        };
        let reviewed = runtime.plan_sys_bootstrap(request.clone()).await.unwrap();
        assert!(reviewed.is_ready(), "{reviewed:#?}");
        let approval = shine_core::plan::PlanApprovalV1::for_reviewed_plan(&reviewed).unwrap();
        let changed = runtime.with_proxy_env(std::collections::BTreeMap::from([(
            "HTTPS_PROXY".into(),
            "http://localhost:8222".into(),
        )]));
        assert_eq!(changed.context().env, env);
        let fresh = changed.plan_sys_bootstrap(request).await.unwrap();
        assert_eq!(
            approval.validate(&fresh),
            Err(shine_core::plan::PlanApprovalError::PlanChanged)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn relative_config_directory_runs_captured_app_generator() {
        use shine_core::install::{AppEntry, AppInstallStrategy, AppManifest, hash_content};
        use shine_core::plan::PlanApprovalV1;
        use shine_core::runtime::*;
        struct Interaction;
        impl RuntimeInteraction for Interaction {
            fn confirm(&mut self, _: &'static str, default: bool) -> Result<bool> {
                Ok(default)
            }
            fn authorize_admin<'a>(
                &'a mut self,
                _: usize,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool>> + Send + 'a>>
            {
                Box::pin(async { Ok(false) })
            }
            fn select_many(
                &mut self,
                _: &'static str,
                _: &[String],
                defaults: &[String],
            ) -> Result<Vec<String>> {
                Ok(defaults.to_vec())
            }
        }
        let relative =
            std::path::PathBuf::from(format!("target/relative-app-{}", uuid::Uuid::new_v4()));
        let root = std::path::absolute(&relative).unwrap();
        let config = Config::new_for_test(&relative);
        let context = from_config(&config).await.unwrap().context().clone();
        for path in [
            &context.home_dir,
            &context.shine_dir,
            &context.presets_dir,
            &context.bin_dir,
            &context.app_default_dest_root,
        ] {
            assert!(path.is_absolute(), "{}", path.display());
        }
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                br#"metadata_schema_version = 2
dest = '~/.config/demo'
[permissions]
schema_version = 1
environment = [{ name = 'SOURCE', sensitivity = 'plain' }]
[[files]]
source = 'generated.txt'
generator = { script = 'gen.sh', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
"#
                .to_vec(),
            )
            .file("app/demo/generated.txt", b"fallback".to_vec())
            .file("app/demo/gen.sh", b"#!/bin/sh\nprintf generated\n".to_vec())
            .build();
        let mut context = context;
        context.env.insert("SOURCE".into(), "yes".into());
        let runtime = CoreRuntime::new(RealHost, context, snapshot);
        let destination = root.join(".config/demo/generated.txt");
        runtime
            .host()
            .write_atomic(&destination, b"installed")
            .await
            .unwrap();
        AppManifest {
            schema_version: 2,
            entries: vec![AppEntry {
                source: "app/demo/generated.txt".into(),
                destination: destination.clone(),
                backup: None,
                content_hash: hash_content(b"installed"),
                install_strategy: AppInstallStrategy::Copy,
                uses_env: false,
                requires_admin: false,
            }],
        }
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
        let request = AppRefreshPlanRequest {
            category: "demo".into(),
            file: None,
            force: false,
            input_versions: PlanningInputVersions::default(),
        };
        let plan = runtime.plan_app_refresh(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let report = runtime
            .refresh_app_generators_approved(
                request,
                &approval,
                &mut NullObserver,
                &mut Interaction,
            )
            .await
            .unwrap();
        assert!(
            report.files.iter().all(|file| file.error.is_none()),
            "{report:?}"
        );
        assert_eq!(
            runtime.host().read(&destination).await.unwrap(),
            b"generated"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn adapter_captures_embedded_presets_without_exposing_rust_embed_to_core() {
        let root =
            std::env::temp_dir().join(format!("shine-core-adapter-{}", uuid::Uuid::new_v4()));
        let config = Config::new_for_test(&root);
        let runtime = from_config(&config).await.unwrap();
        assert!(runtime.presets().get("app/ghostty/shine.toml").is_some());
        assert_eq!(runtime.context().home_dir, root);
    }
}
