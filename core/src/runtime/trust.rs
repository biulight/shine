use super::{
    AppCategory, CoreRuntime, PresetSourceKind, ShellCategory, ShellFile, SysInstall, SysItem,
};
use crate::permission::PermissionDeclarationV1;
use crate::plan::PermissionSetV1;
use crate::trust::{
    TrustCapabilityV1, TrustDecisionV1, TrustRequirementV1, TrustSourceV1, evaluate_trust,
};
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalCodeRequirementReport {
    pub requirements: Vec<TrustRequirementV1>,
}

impl<H> CoreRuntime<H> {
    pub async fn external_code_requirements(
        &self,
        target: &str,
    ) -> Result<ExternalCodeRequirementReport> {
        let os_id = match self.context().platform {
            super::RuntimePlatform::Macos => "macos",
            super::RuntimePlatform::Linux => "ubuntu",
            super::RuntimePlatform::Windows => "windows",
        };
        self.external_code_requirements_for_os(target, os_id).await
    }

    /// Query Sys item identities for an explicitly captured OS. Profile targets carry their own OS.
    pub async fn external_code_requirements_for_os(
        &self,
        target: &str,
        os_id: &str,
    ) -> Result<ExternalCodeRequirementReport> {
        if target == "preset" {
            let mut requirements = Vec::new();
            for category in self.app_categories(None)? {
                requirements.extend(self.app_external_code_requirements(&category)?);
            }
            for category in self.shell_categories(None)? {
                for file in &category.files {
                    requirements.extend(self.shell_external_code_requirements(&category, file)?);
                }
            }
            if let Some(loaded) = self.load_optional_sys_preset(os_id)? {
                requirements.extend(self.sys_base_profile_requirements(os_id)?);
                for item in &loaded.manifest.items {
                    requirements.extend(self.sys_external_code_requirements(os_id, item)?);
                }
            }
            requirements.sort_by(|left, right| {
                (&left.target, left.capability).cmp(&(&right.target, right.capability))
            });
            return Ok(ExternalCodeRequirementReport { requirements });
        }
        if let Some(category_name) = target.strip_prefix("app/") {
            let category = self
                .app_categories(Some(category_name))?
                .into_iter()
                .find(|category| category.name == category_name)
                .with_context(|| format!("app preset category not found: {category_name}"))?;
            return Ok(ExternalCodeRequirementReport {
                requirements: self.app_external_code_requirements(&category)?,
            });
        }
        if let Some(shell_target) = target.strip_prefix("shell/") {
            let (category_name, command_name) =
                shell_target.split_once('/').with_context(|| {
                    format!("trust Shell target must be shell/<category>/<command>: {target}")
                })?;
            let category = self
                .shell_categories(Some(category_name))?
                .into_iter()
                .find(|category| category.name == category_name)
                .with_context(|| format!("shell preset category not found: {category_name}"))?;
            let file = category
                .files
                .iter()
                .find(|file| file.command_name == command_name)
                .with_context(|| format!("shell command not found: {target}"))?;
            return Ok(ExternalCodeRequirementReport {
                requirements: self.shell_external_code_requirements(&category, file)?,
            });
        }
        if let Some(os_id) = target.strip_prefix("sys/profile/") {
            if !matches!(os_id, "macos" | "ubuntu" | "arch" | "windows") {
                bail!("invalid Sys profile OS: {os_id}");
            }
            self.load_sys_preset(os_id).await?;
            return Ok(ExternalCodeRequirementReport {
                requirements: self.sys_base_profile_requirements(os_id)?,
            });
        }
        if let Some(item_id) = target.strip_prefix("sys/") {
            let loaded = self.load_sys_preset(os_id).await?;
            let item = loaded
                .manifest
                .items
                .iter()
                .find(|item| item.id == item_id)
                .with_context(|| format!("unknown sys item `{item_id}` for {os_id}"))?;
            return Ok(ExternalCodeRequirementReport {
                requirements: self.sys_external_code_requirements(os_id, item)?,
            });
        }
        bail!(
            "trust target must be preset, app/<category>, shell/<category>/<command>, sys/<item>, or sys/profile/<os>: {target}"
        )
    }

    pub(crate) fn app_external_code_requirements(
        &self,
        category: &AppCategory,
    ) -> Result<Vec<TrustRequirementV1>> {
        let target = format!("app/{}", category.name);
        let prefix = format!("app/{}/", category.name);
        let permissions_declared = category.permissions.is_some();
        let permissions = declared_permissions(category.permissions.as_ref())?;
        let generator_paths = category
            .files
            .iter()
            .filter_map(|file| file.generator.as_ref())
            .map(|generator| {
                format!(
                    "app/{}/{}",
                    category.name,
                    generator.script.to_string_lossy().replace('\\', "/")
                )
            })
            .collect::<Vec<_>>();
        let category_paths = category_paths(self, &prefix);
        let mut output = Vec::new();

        if (!category.post_install.is_empty() || !category.post_upgrade.is_empty())
            && any_external(self, category_paths.iter().copied())
        {
            output.push(self.requirement(
                &target,
                TrustCapabilityV1::AppHook,
                category_paths.iter().copied(),
                permissions_declared,
                permissions.clone(),
            )?);
        }

        if !generator_paths.is_empty() && any_external(self, category_paths.iter().copied()) {
            output.push(self.requirement(
                &target,
                TrustCapabilityV1::AppGenerator,
                category_paths.iter().copied(),
                permissions_declared,
                permissions.clone(),
            )?);
        }

        if category.artifact.is_some() && any_external(self, category_paths.iter().copied()) {
            output.push(self.requirement(
                &target,
                TrustCapabilityV1::AppArtifact,
                category_paths.iter().copied(),
                permissions_declared,
                permissions,
            )?);
        }
        Ok(output)
    }

    pub(crate) fn sys_base_profile_requirements(
        &self,
        os_id: &str,
    ) -> Result<Vec<TrustRequirementV1>> {
        if !external_profile_base(self, os_id) {
            return Ok(Vec::new());
        }
        Ok(vec![self.requirement(
            &format!("sys/profile/{os_id}"),
            TrustCapabilityV1::SysProfileCode,
            category_paths(self, &format!("sys/{os_id}/")),
            false,
            PermissionSetV1::default(),
        )?])
    }

    pub(crate) fn sys_external_code_requirements(
        &self,
        os_id: &str,
        item: &SysItem,
    ) -> Result<Vec<TrustRequirementV1>> {
        let target = format!("sys/{}", item.id);
        let prefix = format!("sys/{os_id}/");
        let permissions_declared = item.permissions.is_some();
        let permissions = declared_permissions(item.permissions.as_ref())?;
        let category_paths = category_paths(self, &prefix);
        let mut output = Vec::new();
        if matches!(&item.install, Some(SysInstall::Script { .. }))
            && any_external(self, category_paths.iter().copied())
        {
            output.push(self.requirement(
                &target,
                TrustCapabilityV1::SysBootstrapScript,
                category_paths.iter().copied(),
                permissions_declared,
                permissions.clone(),
            )?);
        }

        let executable_integration = item
            .shell
            .iter()
            .any(|integration| integration.has_executable_code());
        if (executable_integration || external_profile_base(self, os_id))
            && (any_external(self, category_paths.iter().copied())
                || (executable_integration && self.context().is_external_presets))
        {
            output.push(self.requirement(
                &target,
                TrustCapabilityV1::SysProfileCode,
                category_paths.iter().copied(),
                permissions_declared,
                permissions,
            )?);
        }
        Ok(output)
    }

    pub(crate) fn shell_external_code_requirements(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
    ) -> Result<Vec<TrustRequirementV1>> {
        let target = format!("shell/{}/{}", category.name, file.command_name);
        let prefix = format!("shell/{}/", category.name);
        let permissions_declared = file.permissions.is_some();
        let permissions = declared_permissions(file.permissions.as_ref())?;
        let category_paths = category_paths(self, &prefix);
        if !any_external(self, category_paths.iter().copied()) {
            return Ok(Vec::new());
        }
        Ok(vec![self.requirement(
            &target,
            TrustCapabilityV1::ShellCommand,
            category_paths,
            permissions_declared,
            permissions,
        )?])
    }

    pub(crate) fn trust_decision(&self, requirement: &TrustRequirementV1) -> TrustDecisionV1 {
        let persistent = evaluate_trust(&self.context().trust_grants, requirement);
        if persistent.is_trusted() {
            persistent
        } else if self
            .operation_code_grants
            .iter()
            .any(|grant| grant.matches(requirement))
        {
            TrustDecisionV1::Trusted
        } else {
            persistent
        }
    }

    pub(super) fn app_external_source_kinds(&self, category: &str) -> BTreeSet<PresetSourceKind> {
        category_paths(self, &format!("app/{category}/"))
            .into_iter()
            .filter_map(|path| self.presets().origin(path))
            .map(|origin| origin.source_kind)
            .filter(|kind| *kind != PresetSourceKind::Embedded)
            .collect()
    }

    pub(crate) fn app_capability_trusted(
        &self,
        category: &AppCategory,
        capability: TrustCapabilityV1,
    ) -> Result<bool> {
        let requirements = self.app_external_code_requirements(category)?;
        Ok(requirements
            .iter()
            .filter(|requirement| requirement.capability == capability)
            .all(|requirement| self.trust_decision(requirement).is_trusted()))
    }

    pub(crate) fn sys_capability_trusted(
        &self,
        os_id: &str,
        item: &SysItem,
        capability: TrustCapabilityV1,
    ) -> Result<bool> {
        let requirements = self.sys_external_code_requirements(os_id, item)?;
        Ok(requirements
            .iter()
            .filter(|requirement| requirement.capability == capability)
            .all(|requirement| self.trust_decision(requirement).is_trusted()))
    }

    pub(crate) fn shell_command_trusted(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
    ) -> Result<bool> {
        if self.context().external_shell_mode == super::ExternalShellMode::Live {
            return self.shell_command_development_trusted(category, file);
        }
        Ok(self
            .shell_external_code_requirements(category, file)?
            .iter()
            .all(|requirement| self.trust_decision(requirement).is_trusted()))
    }

    pub(crate) fn shell_command_development_trusted(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
    ) -> Result<bool> {
        Ok(self
            .shell_external_code_requirements(category, file)?
            .iter()
            .all(|requirement| {
                self.trust_decision(requirement) == TrustDecisionV1::DevelopmentTrusted
            }))
    }

    fn requirement<'a>(
        &self,
        target: &str,
        capability: TrustCapabilityV1,
        paths: impl IntoIterator<Item = &'a str>,
        permissions_declared: bool,
        permissions: PermissionSetV1,
    ) -> Result<TrustRequirementV1> {
        let paths = paths.into_iter().collect::<BTreeSet<_>>();
        if self.context().overlay_source == super::OverlaySource::Unverified
            && paths.iter().any(|path| self.presets().is_overlay(path))
        {
            bail!(
                "unverified managed overlay; review the Git source and run 'shine preset pull' before using its code"
            );
        }
        let mut code_digest = self.presets().code_digest_v1(paths.iter().copied())?;
        let mut development_source = development_source(self, paths.iter().copied())?;
        if let Some(categories) = &self.context().implicit_cache_categories
            && (target.starts_with("app/") || target.starts_with("shell/"))
            && paths.iter().any(|path| {
                self.presets()
                    .origin(path)
                    .is_some_and(|origin| origin.source_kind == PresetSourceKind::External)
            })
        {
            let category = target
                .strip_prefix("shell/")
                .and_then(|_| target.rsplit_once('/'))
                .map_or(target, |(category, _)| category);
            if categories.contains(category) {
                bail!(
                    "implicit preset source may contain an old Shine cache; set SHINE_PRESETS to the intended source root and review the code again"
                );
            }
            // Retired releases may have extracted categories no longer in
            // today's bundle. Never transfer pre-migration or explicit grants.
            let scoped = |value: crate::plan::SnapshotDigestV1| -> Result<_> {
                let mut digest = crate::plan::SnapshotDigestV1::builder("shine.implicit-preset.v1");
                digest.add_observation("identity", value.as_hex())?;
                Ok(digest.finish())
            };
            code_digest = scoped(code_digest)?;
            if let Some(source) = &mut development_source {
                source.identity = scoped(source.identity)?;
            }
        }
        Ok(TrustRequirementV1 {
            target: target.to_string(),
            capability,
            code_digest,
            permissions_declared,
            permissions,
            development_source,
        })
    }
}

fn development_source<'a, H>(
    runtime: &CoreRuntime<H>,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<Option<TrustSourceV1>> {
    let mut sources = BTreeSet::new();
    for path in paths {
        let Some(origin) = runtime.presets().origin(path) else {
            continue;
        };
        if origin.source_kind == PresetSourceKind::Embedded {
            continue;
        }
        let Some(root) = origin.category_root.as_ref() else {
            return Ok(None);
        };
        let root = if let Some(roots) = &runtime.context().development_roots {
            let Some(category) = roots
                .get(&origin.source_kind)
                .and_then(|physical| super::preset::category_root(physical, path))
            else {
                return Ok(None);
            };
            category
        } else {
            root.clone()
        };
        sources.insert((origin.source_kind, root));
    }
    if sources.is_empty() {
        return Ok(None);
    }
    let mut builder = crate::plan::SnapshotDigestV1::builder("development-source");
    let mut labels = Vec::with_capacity(sources.len());
    for (index, (kind, root)) in sources.into_iter().enumerate() {
        if kind == PresetSourceKind::Overlay
            && let super::OverlaySource::Managed(identity) = runtime.context().overlay_source
        {
            builder.add_observation(format!("source:{index}:managed-git"), identity.as_hex())?;
        }
        let kind = match kind {
            PresetSourceKind::Embedded => "embedded",
            PresetSourceKind::External => "external",
            PresetSourceKind::Overlay => "overlay",
        };
        builder.add_observation(format!("source:{index}:kind"), kind)?;
        builder.add_observation(format!("source:{index}:path"), source_path_bytes(&root))?;
        let label = root.to_string_lossy().replace('\\', "/");
        labels.push(format!("{kind}:{label}"));
    }
    Ok(Some(TrustSourceV1 {
        identity: builder.finish(),
        labels,
    }))
}

#[cfg(unix)]
fn source_path_bytes(path: &std::path::Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(windows)]
fn source_path_bytes(path: &std::path::Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn source_path_bytes(path: &std::path::Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

fn declared_permissions(declaration: Option<&PermissionDeclarationV1>) -> Result<PermissionSetV1> {
    Ok(declaration
        .map(PermissionDeclarationV1::permission_set)
        .transpose()?
        .unwrap_or_default())
}

fn is_external<H>(runtime: &CoreRuntime<H>, logical: &str) -> bool {
    runtime
        .presets()
        .origin(logical)
        .is_some_and(|origin| origin.source_kind != PresetSourceKind::Embedded)
}

fn any_external<'a, H>(runtime: &CoreRuntime<H>, paths: impl IntoIterator<Item = &'a str>) -> bool {
    paths.into_iter().any(|path| is_external(runtime, path))
}

fn external_profile_base<H>(runtime: &CoreRuntime<H>, os_id: &str) -> bool {
    let ext = if os_id == "windows" { "ps1" } else { "sh" };
    ["pre", "post"].into_iter().any(|phase| {
        let logical = format!("sys/{os_id}/profile/base.{phase}.{ext}");
        runtime
            .presets()
            .get(&logical)
            .is_some_and(crate::runtime::sys_profile::has_code)
            && is_external(runtime, &logical)
    })
}

fn category_paths<'a, H>(runtime: &'a CoreRuntime<H>, prefix: &str) -> Vec<&'a str> {
    runtime
        .presets()
        .paths()
        .filter(|path| path.starts_with(prefix))
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{InMemoryHost, PresetSnapshot, RuntimeContext, RuntimePlatform};
    use std::path::PathBuf;

    fn external_context(home: PathBuf) -> RuntimeContext {
        let shine = home.join(".shine");
        let mut context = RuntimeContext::isolated(
            home,
            shine.clone(),
            shine.join("presets"),
            shine.join("bin"),
            RuntimePlatform::Linux,
        );
        context.is_external_presets = true;
        context
    }

    fn external_sys_runtime(manifest: &str) -> CoreRuntime<InMemoryHost> {
        let context = external_context(PathBuf::from("/home/test"));
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file("sys/ubuntu/shine.toml", manifest.as_bytes().to_vec())
            .file(
                "sys/ubuntu/profile/base.pre.sh",
                b"export PATH=\"$HOME/.local/bin:$PATH\"\n".to_vec(),
            )
            .build();
        CoreRuntime::new(InMemoryHost::new(), context, snapshot)
    }

    fn external_shell_runtime() -> CoreRuntime<InMemoryHost> {
        let home = std::env::temp_dir().join("shine-external-shell-trust");
        let mut context = external_context(home);
        context.shell = crate::runtime::ShellType::Bash;
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "shell/tools/shine.toml",
                b"[[files]]\nsource = 'tool.sh'\ntarget = 'tool'\nplatforms = ['unix']\n".to_vec(),
            )
            .file("shell/tools/tool.sh", b"#!/bin/sh\n".to_vec())
            .build();
        CoreRuntime::new(InMemoryHost::new(), context, snapshot)
    }

    fn external_app_runtime(hook: &[u8], helper: &[u8]) -> CoreRuntime<InMemoryHost> {
        let context = external_context(PathBuf::from("/home/test"));
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\npost_install = { script = 'hooks/install' }\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'config.toml'\n"
                    .to_vec(),
            )
            .file("app/demo/config.toml", b"value = true\n".to_vec())
            .file("app/demo/hooks/install", hook.to_vec())
            .file("app/demo/hooks/helper.unknown", helper.to_vec())
            .build();
        CoreRuntime::new(InMemoryHost::new(), context, snapshot)
    }

    async fn app_requirement(hook: &[u8], helper: &[u8]) -> TrustRequirementV1 {
        let report = external_app_runtime(hook, helper)
            .external_code_requirements("app/demo")
            .await
            .unwrap();
        let [requirement] = report
            .requirements
            .try_into()
            .expect("one App hook requirement");
        requirement
    }

    #[tokio::test]
    async fn app_digest_covers_extensionless_hook_and_unknown_extension_helper() {
        let hook = b"#!/bin/sh\necho before\n";
        let helper = b"helper before";
        let original = app_requirement(hook, helper).await;
        let changed_hook = app_requirement(b"#!/bin/sh\necho after\n", helper).await;
        let changed_helper = app_requirement(hook, b"helper after").await;
        assert_ne!(original.code_digest, changed_hook.code_digest, "hook edit");
        assert_ne!(
            original.code_digest, changed_helper.code_digest,
            "helper edit"
        );
    }

    #[tokio::test]
    async fn development_grant_binds_the_category_root_and_survives_code_edits() {
        let helper = b"helper before";
        let before = app_requirement(b"#!/bin/sh\necho before\n", helper).await;
        let source = before.development_source.as_ref().unwrap();
        assert_eq!(source.labels, ["external:/presets/app/demo"]);
        let grant = crate::trust::TrustGrantV1::for_development_requirement(&before).unwrap();
        let mut after = external_app_runtime(b"#!/bin/sh\necho after\n", helper);
        after.context_mut_for_test().trust_grants = vec![grant];
        let category = after.app_categories(Some("demo")).unwrap().remove(0);

        assert!(
            after
                .app_capability_trusted(&category, TrustCapabilityV1::AppHook)
                .unwrap()
        );
    }

    #[tokio::test]
    async fn shell_and_batch_requirements_are_target_local_and_snapshot_bound() {
        let runtime = external_shell_runtime();
        let direct = runtime
            .external_code_requirements("shell/tools/tool")
            .await
            .unwrap();
        let batch = runtime.external_code_requirements("preset").await.unwrap();

        assert_eq!(direct.requirements, batch.requirements);
        assert_eq!(direct.requirements.len(), 1);
        let requirement = &direct.requirements[0];
        assert_eq!(requirement.target, "shell/tools/tool");
        assert_eq!(requirement.capability, TrustCapabilityV1::ShellCommand);
        assert!(!requirement.permissions_declared);
        assert!(requirement.permissions.is_empty());
    }

    #[tokio::test]
    async fn external_profile_distinguishes_missing_and_empty_permission_declarations() {
        for (declaration, declared) in [("", false), ("permissions = { schema_version = 1 }", true)]
        {
            let runtime = external_sys_runtime(&format!(
                "version = 2\n\
                 [[items]]\n\
                 id = 'neovim'\n\
                 label = 'Neovim'\n\
                 {declaration}\n\
                 detect = {{ kind = 'command', command = 'nvim' }}\n\
                 install = {{ kind = 'package', provider = 'apt', package = 'neovim' }}\n"
            ));
            let report = runtime
                .external_code_requirements("sys/neovim")
                .await
                .unwrap();
            assert_eq!(report.requirements.len(), 1);
            assert_eq!(
                report.requirements[0].permissions_declared, declared,
                "{declaration:?}"
            );
            assert!(report.requirements[0].permissions.is_empty());
        }
    }
}
