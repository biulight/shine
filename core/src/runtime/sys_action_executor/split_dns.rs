//! Sys split dns; resource rules remain domain-owned.
use super::*;
use crate::runtime::sys::{split_dns_resource_key, split_dns_uses_file};

fn same_resource(old: &SysSplitDnsStateV1, new: &SysSplitDnsStateV1) -> bool {
    split_dns_resource_key(&old.os_id, &old.item_id, &old.resource)
        == split_dns_resource_key(&new.os_id, &new.item_id, &new.resource)
}

pub(super) async fn assess_split_dns(
    host: &impl SplitDnsObservationHost,
    previous: Option<&SysSplitDnsStateV1>,
    desired: Option<&SysSplitDnsStateV1>,
    committed: bool,
) -> Result<SysRecoveryAssessment> {
    previous.or(desired).context("split DNS transition state")?;
    let previous_state = match previous {
        Some(state) => observe_dns_match(host, state).await?,
        None => None,
    };
    let desired_state = match desired {
        Some(state) => observe_dns_match(host, state).await?,
        None => None,
    };
    if committed
        && previous
            .into_iter()
            .chain(desired)
            .all(|s| split_dns_uses_file(&s.os_id) || s.os_id == "windows")
    {
        let same_resource = previous
            .zip(desired)
            .is_some_and(|(old, new)| same_resource(old, new));
        return Ok(
            if (same_resource || previous_state.is_none()) && desired_state == desired.map(|_| true)
            {
                SysRecoveryAssessment::Unchanged
            } else {
                SysRecoveryAssessment::Blocked
            },
        );
    }
    if let (Some(old), Some(new)) = (previous, desired)
        && !same_resource(old, new)
    {
        return Ok(match (previous_state, desired_state) {
            (Some(true), None) => SysRecoveryAssessment::Unchanged,
            (None, Some(true)) => SysRecoveryAssessment::Rollback,
            (Some(true), Some(true)) if file_dns_move(old, new) => {
                SysRecoveryAssessment::BothDnsFilesPresent
            }
            _ => SysRecoveryAssessment::Blocked,
        });
    }
    let exists = previous_state.is_some() || desired_state.is_some();
    Ok(if previous_state == Some(true) {
        SysRecoveryAssessment::Unchanged
    } else if (desired.is_none() && !exists) || desired_state == Some(true) {
        SysRecoveryAssessment::Rollback
    } else if previous.is_none() && !exists {
        SysRecoveryAssessment::Unchanged
    } else {
        SysRecoveryAssessment::Blocked
    })
}

fn file_dns_move(old: &SysSplitDnsStateV1, new: &SysSplitDnsStateV1) -> bool {
    old.os_id == new.os_id && split_dns_uses_file(&old.os_id) && old.resource != new.resource
}

pub(super) async fn apply_split_dns_transition(
    host: &impl SplitDnsHost,
    previous: Option<&SysSplitDnsStateV1>,
    desired: Option<&SysSplitDnsStateV1>,
) -> Result<()> {
    if let Some(desired) = desired {
        host.apply_split_dns(&split_dns_request(desired)).await?;
    }
    if let Some(previous) = previous
        && desired.is_none_or(|desired| !same_resource(previous, desired))
    {
        host.remove_split_dns(&split_dns_request(previous)).await?;
    }
    Ok(())
}

pub(super) async fn recover_split_dns_transition(
    host: &impl SplitDnsHost,
    previous: Option<&SysSplitDnsStateV1>,
    desired: Option<&SysSplitDnsStateV1>,
) -> Result<()> {
    if let (Some(old), Some(new)) = (previous, desired)
        && file_dns_move(old, new)
    {
        // Restore the old rule first so an interruption leaves at least one exact rule.
        match assess_split_dns(host, previous, desired, false).await? {
            SysRecoveryAssessment::Unchanged => return Ok(()),
            SysRecoveryAssessment::Rollback => {
                host.apply_split_dns(&split_dns_request(old)).await?
            }
            SysRecoveryAssessment::BothDnsFilesPresent => {}
            SysRecoveryAssessment::Blocked => bail!("split DNS files changed during recovery"),
        }
        return host.remove_split_dns(&split_dns_request(new)).await;
    }
    if let Some(desired) = desired
        && observe_dns_match(host, desired).await? == Some(true)
        && previous.is_none_or(|previous| !same_resource(previous, desired))
    {
        host.remove_split_dns(&split_dns_request(desired)).await?;
    }
    if let Some(previous) = previous {
        host.apply_split_dns(&split_dns_request(previous)).await?;
    }
    Ok(())
}

pub(super) fn split_dns_request(state: &SysSplitDnsStateV1) -> SplitDnsRequest {
    let marker = format!("Managed by shine: split-dns:{}", state.item_id);
    let content = if state.os_id == "windows" {
        format!(
            "{marker}\n{}\n{}",
            state.resource.display(),
            state.servers.join(",")
        )
        .into_bytes()
    } else if state.os_id == "macos" {
        format!(
            "# {marker}\n{}\n",
            state
                .servers
                .iter()
                .map(|server| format!("nameserver {server}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
        .into_bytes()
    } else {
        format!(
            "# {marker}\n[Resolve]\nDNS={}\nDomains=~{}\n",
            state.servers.join(" "),
            state.domain
        )
        .into_bytes()
    };
    SplitDnsRequest {
        os_id: state.os_id.clone(),
        item_id: state.item_id.clone(),
        domain: state.domain.clone(),
        servers: state.servers.clone(),
        resource: state.resource.clone(),
        content,
    }
}

// None means absent. A present resource must match both the recorded hash and expected bytes.
async fn observe_dns_match(
    host: &impl SplitDnsObservationHost,
    state: &SysSplitDnsStateV1,
) -> Result<Option<bool>> {
    let request = split_dns_request(state);
    let current = host.inspect_split_dns(&request).await?;
    Ok(current.exists.then(|| {
        hash_content(&current.content) == state.content_hash && current.content == request.content
    }))
}
