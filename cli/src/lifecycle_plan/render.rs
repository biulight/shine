//! Pure terminal projection of reviewed Plans; never creates approval.

mod blocked;
mod bootstrap;
mod code_boundaries;
mod compact;
mod detailed;
mod install_summary;
mod labels;
mod permissions;
mod upgrade;

pub(crate) use blocked::ADMIN_JSON_HANDOFF_NOTICE;
pub(super) use blocked::blocked_plan_error;
#[cfg(test)]
pub(super) use blocked::blocked_plan_message;
pub(super) use bootstrap::*;
pub(super) use code_boundaries::*;
pub(super) use compact::*;
pub(super) use detailed::*;
pub(super) use install_summary::render_install_summary;
#[cfg(test)]
pub(super) use labels::{PlanActionTone, plan_action_tone};
pub(crate) use labels::{permission_name, styled_action_name};
pub(super) use labels::{stale_app_source_guidance, style_plan_action};
pub(crate) use permissions::permission_group;
pub(super) use permissions::{
    render_bootstrap_permissions, render_compact_permissions, render_scope_summary,
};
