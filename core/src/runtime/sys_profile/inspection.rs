//! Read-only comparison. A startup file may leave this module only as isolated loader blocks.
use super::*;
use crate::runtime::{FileSystemObservationHost, SysItem};

pub struct SysDifference {
    pub resource: String,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub moved: bool,
    pub safe_text: bool,
    pub sole_item: Option<String>,
}

// Approve the entire context, including unchanged lines. Arbitrary shell code
// and unmarked base templates are never attributed to an individual item.
fn phase_scope(before: &[u8], after: &[u8]) -> Option<Option<String>> {
    let mut ids = std::collections::BTreeSet::new();
    for bytes in [before, after] {
        let mut section = false;
        for line in std::str::from_utf8(bytes).ok()?.lines().map(str::trim) {
            if line.is_empty() || line == super::files::GENERATED_HEADER.trim_end() {
                continue;
            }
            if let Some(id) = line.strip_prefix(compose::SECTION_PREFIX) {
                if !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                {
                    return None;
                }
                ids.insert(id);
                section = true;
                continue;
            }
            if !section || !path_line(line) {
                return None;
            }
        }
    }
    Some((ids.len() == 1).then(|| ids.first().unwrap().to_string()))
}

fn path_line(line: &str) -> bool {
    matches!(
        line,
        "case \":$PATH:\" in"
            | "esac"
            | "if (-not (($env:PATH -split ';') -contains $shineSysPath)) {"
            | "$env:PATH = \"$shineSysPath;$env:PATH\""
            | "}"
    ) || [
        ("*:", ":*) ;;"),
        ("*) export PATH=", ":\"$PATH\" ;;"),
        ("$shineSysPath = ", ""),
    ]
    .iter()
    .any(|(a, b)| {
        line.strip_prefix(a)
            .and_then(|s| s.strip_suffix(b))
            .is_some_and(|v| {
                v.chars()
                    .all(|c| c.is_alphanumeric() || "/-_.$'\" \\".contains(c))
            })
    })
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub async fn attached_sys_profile(&self, os: &str) -> Result<bool> {
        if !PROFILE_OSES.contains(&os) {
            return Ok(false);
        }
        let owner = self.recorded_profile_owner_matches(os).await?;
        if owner == Some(false) {
            return Ok(false);
        }
        anyhow::ensure!(
            owner.is_some() == self.has_sys_profile_artifacts(os, owner.is_some()).await?,
            "Incomplete Sys ownership evidence. Inspect startup files and use shine sys refresh or shine sys detach."
        );
        if owner.is_some() {
            self.check_previous_sys_profile_recovery(os).await?;
        }
        Ok(owner.is_some())
    }

    pub(in crate::runtime) async fn has_sys_profile_artifacts(
        &self,
        os: &str,
        strict: bool,
    ) -> Result<bool> {
        let home = &self.context().home_dir;
        let mut scripts = false;
        for phase in SysProfilePhase::for_os(os) {
            scripts |= reconcile::read_optional_profile(self.host(), &phase_path(home, os, phase))
                .await?
                .is_some();
        }
        let loaders = self.has_sys_loaders(os, strict || scripts).await?;
        Ok(scripts || loaders)
    }

    // A runtime with no owner or generated files may have unrelated linked dotfiles.
    // Never follow them. Attachment checks and removal require positive evidence.
    pub(super) async fn has_sys_loaders(&self, os: &str, strict: bool) -> Result<bool> {
        let mut loaders = false;
        for path in crate::runtime::sys_profile_block_paths(self.context(), os) {
            if !strict
                && self
                    .host()
                    .metadata(&path)
                    .await
                    .is_ok_and(|m| m.kind == crate::runtime::FileKind::Symlink)
            {
                continue;
            }
            if let Some(bytes) = reconcile::read_optional_profile(self.host(), &path).await? {
                loaders |= sys_owned_blocks_hash(std::str::from_utf8(&bytes)?, os, true)?.is_some();
            }
        }
        Ok(loaders)
    }

    pub async fn sys_profile_differences(&self, os: &str) -> Result<Vec<SysDifference>> {
        let loaded = self.load_sys_preset(os).await?;
        let manifest = self.inspect_sys_run_manifest().await?;
        let enabled = self
            .enabled_profile_items(&loaded.manifest, &manifest, os, None)
            .await?;
        let (phases, changes, _) = self
            .prepare_profile_update(os, &loaded, &enabled, self.context().shell.into())
            .await?;
        let mut rows = Vec::new();
        for p in phases {
            if p.effects().is_some() {
                let before = p.previous.0.unwrap_or_default();
                let after = p.desired.unwrap_or_default();
                let scope = phase_scope(&before, &after);
                rows.push(SysDifference {
                    resource: format!("Sys Shell · {}", p.phase.as_str()),
                    before,
                    after,
                    moved: false,
                    safe_text: scope.is_some(),
                    sole_item: scope.flatten(),
                });
            }
        }
        for change in changes {
            let before = blocks::owned_text(
                std::str::from_utf8(change.previous_bytes.as_deref().unwrap_or_default())?,
                os,
            )?;
            let after = blocks::owned_text(std::str::from_utf8(&change.desired)?, os)?;
            rows.push(SysDifference {
                resource: format!(
                    "{} · Shine blocks",
                    change
                        .file
                        .destination
                        .strip_prefix(&self.context().home_dir)?
                        .display()
                ),
                sole_item: None,
                safe_text: blocks::detach_sys_loader(&before, os, None).is_ok()
                    || blocks::detach_sys_loader(&before, os, Some("zsh")).is_ok(),
                moved: before == after,
                before: before.into_bytes(),
                after: after.into_bytes(),
            });
        }
        Ok(rows)
    }
}

impl<H: FileSystemObservationHost + crate::runtime::SplitDnsObservationHost> CoreRuntime<H> {
    /// Return field names only. Never expose internal domains, server addresses or raw rule data.
    pub async fn sys_dns_differences(&self, os: &str, item: &SysItem) -> Result<Vec<&'static str>> {
        use crate::runtime::sys::{split_dns_host_request, split_dns_receipt};
        let desired = split_dns_receipt(&self.split_dns_item_request(os, item, true)?)?;
        let request = split_dns_host_request(&desired);
        let observed = self.host().inspect_split_dns(&request).await?;
        let manifest = self.inspect_sys_run_manifest().await?;
        let Some(crate::runtime::SystemReceipt::SplitDns(old)) = manifest
            .entries
            .iter()
            .find(|e| e.managed && e.item_id == item.id && e.os_id == os)
            .and_then(|e| e.receipt.as_ref())
        else {
            anyhow::bail!("Missing split DNS receipt")
        };
        let mut fields = Vec::new();
        if old.domain != desired.domain {
            fields.push("domain changed");
        }
        if old.servers != desired.servers {
            fields.push("server list changed");
        }
        if old.resource != desired.resource {
            fields.push("resource changed");
        }
        if !observed.exists {
            fields.push("missing rule or file");
        } else if observed.content != request.content {
            if os == "windows" {
                let (_, values) = std::str::from_utf8(&observed.content)?
                    .split_once('\n')
                    .context("Cannot compare NRPT fields")?;
                let (names, servers): (Vec<String>, Vec<String>) = serde_json::from_str(values)?;
                if names != [desired.resource] {
                    fields.push("live namespace differs");
                }
                if servers != desired.servers {
                    fields.push("live server list differs");
                }
            } else {
                fields.push("live resolver file differs");
            }
        }
        Ok(fields)
    }
}
