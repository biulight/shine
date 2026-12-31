use super::refresh::managed_request;
use super::*;
use crate::config::Config;
use crate::output::escape_controls;
use anyhow::{Context, ensure};
use shine_core::frontend::InspectionStateV1 as State;
use shine_core::plan::{PlanActionV1, PlanStepV1, PlanV1};
use shine_core::runtime::{CoreRuntime, RealHost, SysDifference, SysInitPlanRequest};

fn show_diff(row: SysDifference) {
    let name = escape_controls(&row.resource);
    if row.moved {
        println!("  {name}: move managed block to its startup position");
        return;
    }
    if row.before == row.after {
        println!("  {name}: receipt or permission change");
        return;
    }
    println!(
        "  {name}: {}",
        if row.before.is_empty() {
            "add"
        } else if row.after.is_empty() {
            "remove"
        } else {
            "modify"
        }
    );
    if row.safe_text && row.before.len().max(row.after.len()) <= 65536 {
        let old = String::from_utf8_lossy(&row.before);
        let new = String::from_utf8_lossy(&row.after);
        let diff = crate::output::unified_text_diff(&old, &new, Some(("current", "desired")));
        print!("{}", crate::output::colorize_unified_diff(&diff));
    } else {
        println!("    Content hidden (private or unverified).");
    }
}

pub(super) fn check_removed(
    preset: Option<&LoadedSysPreset>,
    target: Option<&str>,
) -> Result<bool> {
    if let Some(preset) = preset
        && let Some(message) = preset.removed_file_notice()
    {
        let message = escape_controls(&message);
        if target.is_some_and(|id| preset.manifest.removed_files.iter().any(|old| old == id)) {
            anyhow::bail!("{message}");
        }
        eprintln!("Warning: {message}");
        return Ok(true);
    }
    Ok(false)
}

pub(crate) fn warn_removed(runtime: &CoreRuntime<RealHost>, os: &str) -> bool {
    let preset = runtime.load_optional_sys_preset(os).ok().flatten();
    check_removed(preset.as_ref(), None).unwrap_or(false)
}

pub(crate) enum ProfileStatus {
    Detached,
    Current,
    Changed(SysInitPlanRequest),
}

pub(crate) async fn profile_update(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    os: &str,
) -> Result<ProfileStatus> {
    if !runtime.attached_sys_profile(os).await? {
        return Ok(ProfileStatus::Detached);
    }
    ensure!(
        config.schema_version == crate::config::CURRENT_RUNTIME_SCHEMA_VERSION,
        "Run shine state migrate before checking Sys integration."
    );
    let req = SysInitPlanRequest {
        os_id: os.into(),
        attached_only: true,
        migrate: false,
    };
    let plan = runtime.plan_sys_init(req.clone()).await?;
    crate::lifecycle_plan::ensure_preview_ready(&plan)?;
    Ok(
        if plan.steps.iter().any(|s| s.action != PlanActionV1::None) {
            ProfileStatus::Changed(req)
        } else {
            ProfileStatus::Current
        },
    )
}

pub(super) async fn show_profile_diff(
    runtime: &CoreRuntime<RealHost>,
    os: &str,
    item: Option<&str>,
) -> Result<()> {
    let mut shared = false;
    for row in runtime.sys_profile_differences(os).await? {
        if item.is_some() && row.sole_item.as_deref() != item {
            shared = true;
        } else {
            show_diff(row);
        }
    }
    if shared {
        println!(
            "  Shared or unverified Shell changes cannot be attributed to this item. See shine update --diff."
        );
    }
    Ok(())
}

fn has(step: &PlanStepV1, code: &str) -> bool {
    step.diagnostic_codes.iter().any(|c| c == code)
}

pub(super) async fn show_managed_diff(
    runtime: &CoreRuntime<RealHost>,
    os: &str,
    id: &str,
) -> Result<()> {
    let preset = runtime.load_sys_preset(os).await?;
    let item = preset
        .manifest
        .items
        .iter()
        .find(|i| i.id == id)
        .context("missing managed item")?;
    let fields = runtime.sys_dns_differences(os, item).await?;
    let change = format!("{} (private DNS values hidden)", fields.join(", "));
    println!("  sys/{}: {change}", escape_controls(id));
    Ok(())
}

pub(super) fn deferred(step: &PlanStepV1) -> Option<(State, &'static str)> {
    match step.deferred_sys_code()? {
        "sys_admin_deferred" => Some((State::Recorded, "administrator required")),
        "sys_preset_missing" => Some((
            State::PresetMissing,
            "Unknown (preset missing; recorded entry preserved)",
        )),
        _ => None,
    }
}

pub(super) struct ManagedCheck(Result<PlanV1>);
impl ManagedCheck {
    pub(super) async fn observe(
        config: &Config,
        runtime: &CoreRuntime<RealHost>,
        os: &str,
        id: Option<&str>,
    ) -> Self {
        Self(
            runtime
                .plan_managed_sys(managed_request(config, os, id.map(str::to_owned), false))
                .await,
        )
    }

    pub(super) fn state(&self, id: &str) -> (State, String) {
        let step = self.step(id);
        if let Some((state, message)) = step.and_then(deferred) {
            return (state, message.into());
        }
        let (state, message) = match step {
            Some(s) if s.action == PlanActionV1::Preserve => (
                State::UserModified,
                "Present, user modified or ownership changed; preserve",
            ),
            Some(s) if has(s, "sys_observation_failed") => (
                State::Unavailable,
                "Unknown (check incomplete, inspect this item with sys info)",
            ),
            Some(s) if has(s, "sys_file_ownership_conflict") => (
                State::Conflict,
                "Blocked (overlapping managed file or transaction paths)",
            ),
            Some(s) if s.action == PlanActionV1::Blocked => {
                (State::Conflict, "Blocked (conflict or missing input)")
            }
            Some(s) if has(s, "sys_resource_missing") => (State::Missing, "Resource missing"),
            Some(s) if s.action == PlanActionV1::None => (State::Current, "Present, current"),
            Some(_) => (State::UpdateAvailable, "Present, update available"),
            None => {
                return (
                    State::Unavailable,
                    match &self.0 {
                        Err(e) => format!(
                            "Unknown (check incomplete: {})",
                            escape_controls(&e.to_string())
                        ),
                        Ok(_) => "Unknown (check incomplete)".into(),
                    },
                );
            }
        };
        (state, message.into())
    }

    fn step(&self, id: &str) -> Option<&PlanStepV1> {
        self.0
            .as_ref()
            .ok()?
            .steps
            .iter()
            .find(|s| s.target.strip_prefix("sys/") == Some(id))
    }

    fn update_step(&self, id: &str) -> Option<&PlanStepV1> {
        self.step(id)
            .filter(|s| matches!(s.action, PlanActionV1::Create | PlanActionV1::Update))
    }

    pub(super) async fn print_diff(
        &self,
        runtime: &CoreRuntime<RealHost>,
        os: &str,
        id: &str,
    ) -> Result<()> {
        if self.update_step(id).is_some() {
            show_managed_diff(runtime, os, id).await?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct LiveSys {
    pub other: Vec<(shine_core::runtime::SysRunEntry, State, String)>,
    pub batch_blocked: bool,
    pub updates: Vec<SysUpdateRow>,
    pub attention: bool,
}

pub(crate) async fn check_updates(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    diff: bool,
) -> Result<LiveSys> {
    let os = detect_os_id().await?;
    let mut installed: Vec<_> = runtime
        .inspect_sys_run_manifest()
        .await?
        .entries
        .into_iter()
        .filter(|e| e.os_id == os && e.managed)
        .collect();
    installed.sort_by(|a, b| (&a.label, &a.item_id).cmp(&(&b.label, &b.item_id)));
    let check = ManagedCheck::observe(config, runtime, &os, None).await;
    let mut inspection = LiveSys {
        batch_blocked: !check.0.as_ref().is_ok_and(PlanV1::is_ready),
        attention: warn_removed(runtime, &os),
        ..LiveSys::default()
    };
    if inspection.batch_blocked {
        println!("Full upgrade unavailable. Check managed Sys items and pending recovery.");
        inspection.attention = true;
    }
    if let ProfileStatus::Changed(_) = profile_update(config, runtime, &os)
        .await
        .context("Sys Shell check incomplete")?
    {
        let hint = if inspection.batch_blocked {
            ""
        } else {
            " (shine upgrade)"
        };
        println!("Sys Shell integration · update available{hint}");
        if diff {
            show_profile_diff(runtime, &os, None).await?;
        }
        inspection.attention = true;
    }
    for row in installed {
        let id = &row.item_id;
        if row.legacy_file().is_some() {
            inspection.other.push((
                row,
                State::Recorded,
                "Legacy managed-file. No updates. Review with shine sys info.".into(),
            ));
            continue;
        }
        let (state, message) = check.state(id);
        inspection.attention |= state != State::Current;
        if check.update_step(id).is_some() {
            if diff {
                show_managed_diff(runtime, &os, id).await?;
            }
            inspection.updates.push(SysUpdateRow {
                item_id: row.item_id,
                label: row.label,
                details: vec![message],
            });
        } else {
            inspection.other.push((row, state, message));
        }
    }
    Ok(inspection)
}
