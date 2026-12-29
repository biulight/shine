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
    reviewed: SysRecoveryAssessment,
) -> Result<()> {
    use SysRecoveryAssessment::{BothDnsFilesPresent, Rollback, Unchanged};
    anyhow::ensure!(
        matches!(reviewed, Rollback | BothDnsFilesPresent)
            && assess_split_dns(host, previous, desired, false).await? == reviewed,
        crate::plan::PlanApprovalError::PlanChanged
    );
    if let (Some(old), Some(new)) = (previous, desired)
        && file_dns_move(old, new)
    {
        // Keep at least one exact rule throughout the move.
        if reviewed == Rollback {
            host.apply_split_dns(&split_dns_request(old)).await?;
            anyhow::ensure!(
                assess_split_dns(host, previous, desired, false).await? == BothDnsFilesPresent,
                crate::plan::PlanApprovalError::PlanChanged
            );
        }
        host.remove_split_dns(&split_dns_request(new)).await?;
    } else {
        if let Some(new) = desired
            && previous.is_none_or(|old| !same_resource(old, new))
        {
            host.remove_split_dns(&split_dns_request(new)).await?;
        }
        if let Some(old) = previous {
            if desired.is_some_and(|new| !same_resource(old, new)) {
                anyhow::ensure!(
                    observe_dns_match(host, old).await?.is_none(),
                    crate::plan::PlanApprovalError::PlanChanged
                );
            }
            host.apply_split_dns(&split_dns_request(old)).await?;
        }
    }
    anyhow::ensure!(
        assess_split_dns(host, previous, desired, false).await? == Unchanged,
        crate::plan::PlanApprovalError::PlanChanged
    );
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn f18_dns_last_check_stops_changed_install_and_update() {
    let host = crate::runtime::InMemoryHost::new();
    let state = |server: &str| {
        let mut dns = SysSplitDnsStateV1 {
            os_id: "macos".into(),
            item_id: "split-dns".into(),
            domain: "corp.test".into(),
            resource: "/etc/resolver/corp.test".into(),
            servers: vec![server.into()],
            content_hash: 0,
        };
        dns.content_hash = hash_content(&split_dns_request(&dns).content);
        dns
    };
    let old = state("10.0.0.1");
    let new = state("10.0.0.2");
    for previous in [None, Some(&old)] {
        host.put_file(&new.resource, split_dns_request(&new).content);
        assert_eq!(
            assess_split_dns(&host, previous, Some(&new), false)
                .await
                .unwrap(),
            SysRecoveryAssessment::Rollback
        );
        host.put_file(&new.resource, b"local edit".to_vec());
        assert!(
            recover_split_dns_transition(
                &host,
                previous,
                Some(&new),
                SysRecoveryAssessment::Rollback
            )
            .await
            .is_err()
        );
        assert_eq!(host.read(&new.resource).await.unwrap(), b"local edit");
    }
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
