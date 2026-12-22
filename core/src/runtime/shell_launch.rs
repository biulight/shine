//! Invocation-time preparation, separate from approved installation mutations.
use super::shell::{
    ShellManifestEntry, canonical_target, load_shell_manifest_with_host,
    shell_link_spec_from_manifest_entry,
};
use super::{BunDependencyMode, CoreRuntime, FileKind, FileSystemHost, PrivilegedFileSystemHost};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

#[derive(Debug)]
pub struct LiveBunLaunch {
    pub script: PathBuf,
    pub dependencies: BunDependencyMode,
    pub env: Vec<String>,
}

fn validate_live_shell_target(target: &str) -> Result<()> {
    let parts = target.split('/').collect::<Vec<_>>();
    if parts.len() != 3
        || parts[0] != "shell"
        || parts[1..].iter().any(|part| {
            part.is_empty()
                || matches!(*part, "." | "..")
                || part.contains('\\')
                || part.chars().any(char::is_control)
        })
    {
        bail!("expected canonical shell/<category>/<command> target");
    }
    Ok(())
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    /// Capture and render one receipt while holding the lifecycle operation lock.
    /// The returned description owns no lock, configuration values, or runtime.
    pub async fn prepare_live_bun_launch(&self, target: &str) -> Result<LiveBunLaunch> {
        self.with_live_render(target, async |entry| {
            if entry.runtime != "bun" || entry.needs_source {
                bail!("installed command is not a transformed Live Bun command");
            }
            let spec = shell_link_spec_from_manifest_entry(entry)?;
            Ok(LiveBunLaunch {
                script: entry.rendered_path.clone(),
                dependencies: spec.bun_dependencies,
                env: entry.env.clone(),
            })
        })
        .await
    }

    pub async fn render_live_shell(&self, target: &str) -> Result<()> {
        self.with_live_render(target, async |_| Ok(())).await
    }

    /// Fish cannot source the Bash launcher. Return one literal path only after
    /// checking that the current receipt still owns the entry being invoked.
    pub async fn prepare_live_shell_source(&self, target: &str) -> Result<String> {
        self.with_live_render(target, async |entry| {
            use super::launcher::{
                prepare_launcher_resources, prepared_launcher_resource_is_exact,
            };
            if entry.runtime != "native" || !entry.needs_source {
                bail!("installed command is not a sourced Native Live command");
            }
            let spec = shell_link_spec_from_manifest_entry(entry)?;
            for resource in prepare_launcher_resources(&self.context().bin_dir, &spec) {
                if !prepared_launcher_resource_is_exact(self.host(), &resource).await? {
                    bail!("installed Native Live launcher has changed");
                }
            }
            let path = entry
                .rendered_path
                .to_str()
                .filter(|path| !path.contains(['\r', '\n']))
                .context("expected a single UTF-8 path for Fish source")?;
            Ok(path.to_owned())
        })
        .await
    }

    // The legacy renderer also serves historical two-step Bun launchers.
    // Prepare the caller's result from the exact receipt before any publication.
    async fn with_live_render<T>(
        &self,
        target: &str,
        prepare: impl AsyncFnOnce(&ShellManifestEntry) -> Result<T>,
    ) -> Result<T> {
        validate_live_shell_target(target)?;
        self.check_live_shell_output(target).await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        let _guard = self.io().acquire_privileged_operation().await?;
        if self.shell_operation_journal_bytes().await?.is_some() {
            bail!("an interrupted Shell operation requires explicit recovery");
        }
        self.verify_configuration().await?;
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let mut entries = manifest
            .entries
            .iter()
            .filter(|entry| canonical_target(entry) == target);
        let entry = entries
            .next()
            .context("live shell command is not installed")?;
        if entries.next().is_some() {
            bail!("duplicate installed Shell target");
        }

        if entry.mode != super::ExternalShellMode::Live {
            bail!("shell command is not installed in live mode: {target}");
        }
        if entry.transforms.is_empty() {
            bail!("installed Live command has no rendering step");
        }
        let result = prepare(entry).await?;
        crate::install::transforms::validate(&entry.transforms)?;
        crate::env::validate_shell_env_targets(
            &crate::env::parse_env_specs(&entry.env)?,
            self.context().platform,
        )?;
        let output = self.validate_live_output(entry, &manifest).await?;
        let source = self
            .host()
            .metadata(&entry.source_path)
            .await
            .map_err(|error| error.into_anyhow("inspecting live source"))?;
        if source.kind != FileKind::File {
            bail!("Live Shell source must be a regular file");
        }
        let bytes = self
            .host()
            .read(&entry.source_path)
            .await
            .map_err(|error| error.into_anyhow("reading live source"))?;
        let rendered =
            crate::install::apply_transforms(&entry.transforms, &bytes, &self.context().env)
                .with_context(|| format!("live transform failed for {target}"))?;
        let path = &entry.rendered_path;
        if let Some(current) = output {
            let previous = self
                .host()
                .read(path)
                .await
                .map_err(|error| error.into_anyhow("reading live rendered shell source"))?;
            self.held_locks.verify()?;
            if previous == rendered {
                if let Some(mode) = source.unix_mode
                    && !super::shell_action_executor::shell_unix_modes_match(
                        current.unix_mode,
                        Some(mode),
                    )
                {
                    self.io()
                        .set_mode(path, mode)
                        .await
                        .map_err(|error| error.into_anyhow("setting live rendered shell mode"))?;
                }
                return Ok(result);
            }
            self.host()
                .replace_live_rendered_file(
                    &self.context().shine_dir,
                    path,
                    &rendered,
                    source.unix_mode,
                )
                .await
        } else {
            self.held_locks.verify()?;
            self.host()
                .create_rendered_file(&self.context().shine_dir, path, &rendered, source.unix_mode)
                .await
        }
        .context("writing live rendered shell source")?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        FileSystemObservationHost, HostOperation, InMemoryHost, PresetSnapshot, PresetSourceKind,
        RuntimeContext, RuntimePlatform, ShellManifest, ShellManifestEntry,
    };

    const TARGET: &str = "shell/demo/run";

    fn effects(host: &InMemoryHost) -> Vec<HostOperation> {
        host.operations()
            .into_iter()
            .filter(|operation| {
                !matches!(
                    operation,
                    HostOperation::Read(_)
                        | HostOperation::AcquirePrivilegedOperation
                        | HostOperation::AcquireOperationLock(_)
                )
            })
            .collect()
    }

    fn fixture() -> (CoreRuntime<InMemoryHost>, ShellManifestEntry) {
        let root = std::env::temp_dir().join("shine-live-launch-fixture");
        let host = InMemoryHost::new();
        let mut context = RuntimeContext::isolated(
            root.join("home"),
            root.join(".shine"),
            root.join("presets"),
            root.join(".shine/bin"),
            RuntimePlatform::current(),
        );
        context.env.insert("VALUE".into(), "current".into());
        let entry = ShellManifestEntry {
            cache_helpers: Default::default(),
            snapshot_digest: None,
            launcher_format: Some("live-bun-v2".into()),
            launcher_config_dir: Some(context.shine_dir.clone()),
            category: "demo".into(),
            command: "run".into(),
            mode: super::super::ExternalShellMode::Live,
            source_path: root.join("external/shell/demo/run.ts"),
            rendered_path: context.shine_dir.join("rendered/shell/demo/run.ts"),
            runtime: "bun".into(),
            bun_dependencies: None,
            dependency_hash: None,
            transforms: vec!["template".into()],
            env: vec!["TOKEN=ALIAS".into()],
            needs_source: false,
            content_hash: 0,
        };
        host.put_file(&entry.source_path, b"@@VALUE@@".to_vec());
        let runtime = CoreRuntime::new(
            host,
            context,
            PresetSnapshot::builder(PresetSourceKind::External).build(),
        );
        (runtime, entry)
    }

    async fn save(runtime: &CoreRuntime<InMemoryHost>, entries: Vec<ShellManifestEntry>) {
        // Include malformed receipt bytes that a normal save rejects.
        runtime.host().put_file(
            runtime.context().shine_dir.join("shell-manifest.toml"),
            toml::to_string(&ShellManifest {
                entries,
                ..ShellManifest::default()
            })
            .unwrap()
            .into_bytes(),
        );
    }

    async fn assert_rejected_without_effects(
        runtime: &CoreRuntime<InMemoryHost>,
        target: &str,
        case: impl std::fmt::Display,
    ) {
        let before = effects(runtime.host());
        assert!(
            runtime.prepare_live_bun_launch(target).await.is_err(),
            "{case}: {target:?}"
        );
        assert_eq!(effects(runtime.host()), before, "{case}: {target:?}");
    }

    #[tokio::test]
    async fn live_bun_prepare_uses_receipt_and_does_not_rewrite_identical_output() {
        let (runtime, entry) = fixture();
        save(&runtime, vec![entry.clone()]).await;
        let launch = runtime.prepare_live_bun_launch(TARGET).await.unwrap();
        assert_eq!(launch.env, ["TOKEN=ALIAS"]);
        assert_eq!(launch.dependencies, BunDependencyMode::Disabled);
        assert_eq!(
            runtime.host().read(&launch.script).await.unwrap(),
            b"current"
        );
        let mut locked = entry.clone();
        locked.bun_dependencies = Some("locked".into());
        locked.dependency_hash = Some(123);
        save(&runtime, vec![locked]).await;
        assert_eq!(
            runtime
                .prepare_live_bun_launch(TARGET)
                .await
                .unwrap()
                .dependencies,
            BunDependencyMode::Locked
        );
        let before = effects(runtime.host());
        runtime.prepare_live_bun_launch(TARGET).await.unwrap();
        assert_eq!(effects(runtime.host()), before);
        runtime
            .host()
            .put_file(&entry.source_path, b"@@MISSING@@".to_vec());
        assert!(runtime.prepare_live_bun_launch(TARGET).await.is_err());
        assert_eq!(
            runtime.host().read(&launch.script).await.unwrap(),
            b"current"
        );
    }

    #[tokio::test]
    async fn stage45_native_render_requires_a_unique_live_receipt() {
        let (runtime, mut entry) = fixture();
        entry.runtime = "native".into();
        entry.source_path.set_file_name("run.sh");
        entry.rendered_path.set_file_name("run.sh");
        runtime
            .host()
            .put_file(&entry.source_path, b"@@VALUE@@".to_vec());
        entry.env.clear();
        entry.launcher_format = Some("runtime-bound-v1".into());
        save(&runtime, vec![entry.clone(), entry.clone()]).await;
        let before = effects(runtime.host());
        assert!(runtime.render_live_shell(TARGET).await.is_err());
        assert_eq!(effects(runtime.host()), before);
        let mut untransformed = entry.clone();
        untransformed.transforms.clear();
        untransformed.launcher_format = None;
        untransformed.launcher_config_dir = None;
        save(&runtime, vec![untransformed]).await;
        assert!(runtime.render_live_shell(TARGET).await.is_err());
        save(&runtime, vec![entry.clone()]).await;
        runtime.render_live_shell(TARGET).await.unwrap();
        assert_eq!(
            runtime.host().read(&entry.rendered_path).await.unwrap(),
            b"current"
        );
    }

    #[tokio::test]
    async fn stage45_rejects_misdirected_and_conflicting_shared_outputs() {
        for case in [
            "nested",
            "category",
            "sibling",
            "different source",
            "compatible",
        ] {
            let (runtime, mut entry) = fixture();
            let mut entries = Vec::new();
            match case {
                "category" => {
                    entry.rendered_path = runtime
                        .context()
                        .shine_dir
                        .join("rendered/shell/other/run.ts")
                }
                "sibling" => entry.rendered_path.set_file_name("other.ts"),
                _ => {
                    let mut sibling = entry.clone();
                    sibling.command = "other".into();
                    if case == "nested" {
                        sibling.rendered_path = runtime
                            .context()
                            .shine_dir
                            .join("rendered/shell/demo/sub/rendered/shell/demo/run.ts");
                        sibling.source_path = runtime
                            .context()
                            .presets_dir
                            .join("shell/demo/sub/rendered/shell/demo/run.ts");
                    }
                    if case == "different source" {
                        sibling.source_path = runtime
                            .context()
                            .shine_dir
                            .join("alternate/shell/demo/run.ts");
                        runtime
                            .host()
                            .put_file(&sibling.source_path, b"unrelated".to_vec());
                    }
                    entries.push(sibling);
                }
            }
            entries.push(entry.clone());
            save(&runtime, entries).await;
            if matches!(case, "compatible" | "nested") {
                runtime.prepare_live_bun_launch(TARGET).await.unwrap();
                runtime.render_live_shell(TARGET).await.unwrap();
            } else {
                assert_rejected_without_effects(&runtime, TARGET, case).await;
                assert!(runtime.render_live_shell(TARGET).await.is_err(), "{case}");
            }
        }
    }

    #[tokio::test]
    async fn stage45_live_publication_checks_mode_and_keeps_last_good_on_write_failure() {
        let (runtime, entry) = fixture();
        save(&runtime, vec![entry.clone()]).await;
        let output = &entry.rendered_path;
        runtime
            .host()
            .put_file_with_mode(output, b"current".to_vec(), 0o100600);
        runtime
            .host()
            .put_file_with_mode(&entry.source_path, b"@@VALUE@@".to_vec(), 0o100700);
        let before = effects(runtime.host());
        runtime.prepare_live_bun_launch(TARGET).await.unwrap();
        assert_eq!(
            runtime.host().metadata(output).await.unwrap().unix_mode,
            Some(0o100700)
        );
        let after = effects(runtime.host());
        assert!(matches!(
            &after[before.len()..],
            [HostOperation::SetMode { .. }]
        ));
        runtime.render_live_shell(TARGET).await.unwrap();
        assert_eq!(effects(runtime.host()), after);
        runtime
            .host()
            .put_file(&entry.source_path, b"replacement".to_vec());
        runtime.host().fail_write_after(output, 0);
        assert!(runtime.prepare_live_bun_launch(TARGET).await.is_err());
        assert_eq!(runtime.host().read(output).await.unwrap(), b"current");
        assert_eq!(
            runtime.host().metadata(output).await.unwrap().unix_mode,
            Some(0o100700)
        );
    }
    #[tokio::test]
    async fn live_bun_invalid_receipts_fail_before_rendering() {
        let (runtime, entry) = fixture();
        for case in 0..12 {
            let mut invalid = entry.clone();
            match case {
                0 => invalid.runtime = "native".into(),
                1 => invalid.mode = super::super::ExternalShellMode::Snapshot,
                2 => invalid.needs_source = true,
                3 => invalid.transforms.clear(),
                4 => invalid.transforms = vec!["unknown".into()],
                5 => invalid.env = vec!["A=X".into(), "B=X".into()],
                6 => invalid.env = vec!["BAD-NAME".into()],
                7 => invalid.bun_dependencies = Some("unknown".into()),
                8 => invalid.launcher_format = Some("unknown".into()),
                9 => {
                    invalid.rendered_path =
                        runtime.context().shine_dir.join("rendered/../escape.ts")
                }
                10 => invalid.source_path = PathBuf::from("relative.ts"),
                11 => invalid.launcher_config_dir = Some(runtime.context().shine_dir.join("other")),
                _ => unreachable!(),
            }
            save(&runtime, vec![invalid]).await;
            assert_rejected_without_effects(&runtime, TARGET, case).await;
        }
        save(&runtime, vec![entry.clone(), entry.clone()]).await;
        assert_rejected_without_effects(&runtime, TARGET, "duplicate receipt").await;
        save(&runtime, vec![entry]).await;
        for target in [
            "demo/run",
            "shell/demo",
            "shell//run",
            "shell/../run",
            "shell/demo/.",
            "shell/demo/run/extra",
            "shell/demo/\\run",
            "shell/demo/\nrun",
        ] {
            assert_rejected_without_effects(&runtime, target, "invalid target").await;
        }
        runtime.host().put_file(
            runtime
                .context()
                .shine_dir
                .join(super::super::SHELL_OPERATION_JOURNAL_FILE),
            b"corrupt journal".to_vec(),
        );
        assert_rejected_without_effects(&runtime, TARGET, "corrupt journal").await;
        assert!(
            effects(runtime.host())
                .iter()
                .all(|operation| !matches!(operation, HostOperation::Run { .. }))
        );
    }

    #[tokio::test]
    async fn live_bun_rendered_symlink_cannot_redirect_output() {
        let (runtime, entry) = fixture();
        save(&runtime, vec![entry.clone()]).await;
        runtime
            .host()
            .symlink(
                &runtime.context().shine_dir.join("outside"),
                entry.rendered_path.parent().unwrap(),
            )
            .await
            .unwrap();
        assert_rejected_without_effects(&runtime, TARGET, "linked parent").await;
        assert!(runtime.render_live_shell(TARGET).await.is_err());
    }

    #[tokio::test]
    async fn live_bun_legacy_format_upgrade_is_transactional_and_recoverable() {
        verify_legacy_upgrade("run.ts", true, true, false).await;
        #[cfg(windows)]
        verify_legacy_upgrade("run.ts", true, true, true).await;
    }

    #[tokio::test]
    async fn stage44_ordinary_and_native_legacy_upgrade_reconstructs_exact_resources() {
        verify_legacy_upgrade("run.ts", false, true, false).await;
        verify_legacy_upgrade("run.ts", false, false, false).await;
        let native = if cfg!(windows) { "run.ps1" } else { "run.sh" };
        verify_legacy_upgrade(native, true, false, false).await;
    }

    async fn verify_legacy_upgrade(source: &str, transformed: bool, declared: bool, v2: bool) {
        use super::super::launcher::{
            apply_prepared_launcher_resource, prepare_launcher_resources,
            prepared_launcher_resource_is_exact,
        };
        use crate::lifecycle::LifecycleOperation;
        use crate::plan::PlanApprovalV1;
        use crate::runtime::{PlanningInputVersions, ShellPlanRequest};
        let (base, _) = fixture();
        let mut context = base.context().clone();
        context.is_external_presets = true;
        context.external_shell_mode = super::super::ExternalShellMode::Live;
        let bun = source.ends_with(".ts");
        let mut metadata = format!(
            "[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\nenvironment = [{{ name = 'VALUE', sensitivity = 'plain' }}]\n[[files]]\nsource = '{source}'\ntarget = 'run'\n"
        );
        if bun {
            metadata.push_str("runtime = 'bun'\n");
        } else if cfg!(windows) {
            context.shell = super::super::ShellType::PowerShell;
        }
        if transformed {
            metadata.push_str("transforms = ['template']\n");
        }
        if declared {
            metadata.push_str("env = [{ source = 'VALUE', sensitivity = 'plain' }]\n");
        }
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(&context.presets_dir)
            .file("shell/demo/shine.toml", metadata.into_bytes())
            .file(format!("shell/demo/{source}"), b"@@VALUE@@".to_vec())
            .build();
        for (path, bytes) in snapshot.files() {
            base.host()
                .put_file(context.presets_dir.join(path), bytes.clone());
        }
        let mut runtime = CoreRuntime::new(base.host().clone(), context, snapshot);
        runtime.context_mut_for_test().trust_grants = runtime
            .external_code_requirements(TARGET)
            .await
            .unwrap()
            .requirements
            .iter()
            .map(|requirement| {
                crate::trust::TrustGrantV1::for_development_requirement(requirement).unwrap()
            })
            .collect();
        let mut request = ShellPlanRequest {
            operation: LifecycleOperation::Install,
            target: Some("demo/run".into()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        runtime
            .install_shells_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        let mut manifest = ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let old = &mut manifest.entries[0];
        if v2 {
            old.launcher_format = Some("live-bun-v2".into());
        } else {
            old.launcher_format = source.ends_with(".ps1").then(|| "native-cmd-v2".into());
            old.launcher_config_dir = None;
        }
        let old_resources = prepare_launcher_resources(
            &runtime.context().bin_dir,
            &shell_link_spec_from_manifest_entry(old).unwrap(),
        );
        for resource in &old_resources {
            apply_prepared_launcher_resource(runtime.host(), resource)
                .await
                .unwrap();
        }
        manifest.schema_version = if old.launcher_format.is_some() { 2 } else { 1 };
        let manifest_path = runtime.context().shine_dir.join("shell-manifest.toml");
        runtime.host().put_file(
            &manifest_path,
            toml::to_string(&manifest).unwrap().into_bytes(),
        );
        let historical = runtime.host().read(&manifest_path).await.unwrap();
        runtime.inspect_shells().await.unwrap();
        if bun && transformed {
            runtime.prepare_live_bun_launch(TARGET).await.unwrap();
        } else if !bun {
            runtime.render_live_shell(TARGET).await.unwrap();
        }
        assert_eq!(
            runtime.host().read(&manifest_path).await.unwrap(),
            historical
        );
        for resource in &old_resources {
            assert!(
                prepared_launcher_resource_is_exact(runtime.host(), resource)
                    .await
                    .unwrap()
            );
        }
        request.operation = LifecycleOperation::Upgrade;
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        assert!(
            plan.steps.iter().any(|step| step
                .diagnostic_codes
                .iter()
                .any(|code| code == "shell_managed_launcher_update_transaction")),
            "{plan:?}"
        );
        runtime.host().fail_write_after(&manifest_path, 0);
        assert!(
            runtime
                .upgrade_shells_approved(
                    request.clone(),
                    &PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
                )
                .await
                .is_err()
        );
        assert!(runtime.prepare_live_bun_launch(TARGET).await.is_err());
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready(), "{recovery:?}");
        runtime
            .recover_shell_operation_approved(
                &PlanApprovalV1::for_reviewed_plan(&recovery).unwrap(),
            )
            .await
            .unwrap();
        for resource in &old_resources {
            assert!(
                prepared_launcher_resource_is_exact(runtime.host(), resource)
                    .await
                    .unwrap()
            );
        }
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        runtime
            .upgrade_shells_approved(
                request.clone(),
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        let manifest = ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        assert_eq!(
            manifest.entries[0].launcher_format.as_deref(),
            Some(if bun && transformed {
                if cfg!(windows) {
                    "live-bun-v3"
                } else {
                    "live-bun-v2"
                }
            } else {
                "runtime-bound-v1"
            })
        );
        assert_eq!(
            manifest.entries[0].launcher_config_dir.as_ref(),
            Some(&runtime.context().shine_dir)
        );
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert!(
            plan.steps
                .iter()
                .all(|step| step.target != TARGET
                    || step.action != crate::plan::PlanActionV1::Update),
            "{plan:?}"
        );
        let uninstall = ShellPlanRequest {
            operation: LifecycleOperation::Uninstall,
            ..request
        };
        let plan = runtime.plan_shells(uninstall.clone()).await.unwrap();
        runtime
            .uninstall_shells_approved(
                uninstall,
                &PlanApprovalV1::for_reviewed_plan(&plan).unwrap(),
            )
            .await
            .unwrap();
        assert!(
            ShellManifest::load(runtime.host(), &runtime.context().shine_dir)
                .await
                .unwrap()
                .entries
                .is_empty()
        );
    }

    #[tokio::test]
    async fn stage43_bound_receipt_requires_v3_and_survives_interrupted_removal() {
        use super::super::launcher::{
            apply_prepared_launcher_resource, prepare_launcher_resources,
            prepared_launcher_resource_is_exact,
        };
        use crate::lifecycle::LifecycleOperation;
        use crate::plan::PlanApprovalV1;
        use crate::runtime::{PlanningInputVersions, ShellPlanRequest};
        let (mut runtime, mut entry) = fixture();
        runtime.context_mut_for_test().is_external_presets = true;
        runtime.context_mut_for_test().external_shell_mode = super::super::ExternalShellMode::Live;
        entry.launcher_format = Some("runtime-bound-v1".into());
        entry.transforms.clear();
        let host = runtime.host();
        let state = &runtime.context().shine_dir;
        let path = state.join("shell-manifest.toml");
        let manifest = ShellManifest {
            entries: vec![entry.clone()],
            ..ShellManifest::default()
        };
        manifest.save(host, state).await.unwrap();
        let wire = String::from_utf8(host.read(&path).await.unwrap()).unwrap();
        assert!(wire.contains("schema_version = 3"));
        host.put_file(
            &path,
            wire.replace("schema_version = 3", "schema_version = 2")
                .into_bytes(),
        );
        assert!(ShellManifest::load(host, state).await.is_err());
        host.put_file(&path, wire.into_bytes());
        let resources = prepare_launcher_resources(
            &runtime.context().bin_dir,
            &shell_link_spec_from_manifest_entry(&entry).unwrap(),
        );
        for resource in &resources {
            apply_prepared_launcher_resource(host, resource)
                .await
                .unwrap();
            let text = String::from_utf8(host.read(resource.destination()).await.unwrap()).unwrap();
            assert!(
                text.contains("--config-dir")
                    && (text.contains("env run --no-workspace")
                        || text.contains("'env', 'run', '--no-workspace'"))
            );
            assert!(!text.contains("__shell-launch"));
        }
        let request = ShellPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: Some("demo/run".into()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{plan:?}");
        host.fail_write_after(&path, 0);
        assert!(
            runtime
                .uninstall_shells_approved(
                    request.clone(),
                    &PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
                )
                .await
                .is_err()
        );
        let recovery = runtime.plan_shell_operation_recovery().await.unwrap();
        assert!(recovery.is_ready(), "{recovery:?}");
        runtime
            .recover_shell_operation_approved(
                &PlanApprovalV1::for_reviewed_plan(&recovery).unwrap(),
            )
            .await
            .unwrap();
        for resource in &resources {
            assert!(
                prepared_launcher_resource_is_exact(host, resource)
                    .await
                    .unwrap()
            );
        }
        assert_eq!(ShellManifest::load(host, state).await.unwrap(), manifest);
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        runtime
            .uninstall_shells_approved(request, &PlanApprovalV1::for_reviewed_plan(&plan).unwrap())
            .await
            .unwrap();
        assert!(
            String::from_utf8(host.read(&path).await.unwrap())
                .unwrap()
                .contains("schema_version = 2")
        );
    }
}
