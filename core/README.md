# shine-core

Reusable, UI-agnostic lifecycle runtime and domain core for the Shine CLI and future Shine
applications.

## Upgrading from 2.14 to 3.0

Update exhaustive matches and receipt constructors before rebuilding clients.

| Rust contract | Change for callers |
| --- | --- |
| `plan::PlanStepKindV1` | Handle `SysMissingFileReceiptRemoval` when a managed Sys file is missing and no backup needs restoring. The step removes the installation record. |
| `action::ActionKindV1` | Handle `MigrateLegacyShellLauncher { .. }` separately from ordinary launcher updates. The action carries the desired receipt and affected resources. |
| `action::ShellLauncherReceiptV1` | Supply `cache_helpers` and `snapshot_digest` in struct literals. For a receipt with neither recorded, use `Default::default()` and `None`, respectively. Preserve recorded values when rebuilding receipts. |

Plan and approval schemas remain at 4 and the action IR schema remains at 1.
Update readers before sending the new `sys-missing-file-receipt-removal` or
`migrate-legacy-shell-launcher` variants. The new receipt fields default when
absent and are omitted when empty or unset. The 2.14 receipt decoder rejects
unknown fields. A matching schema number alone does not establish compatibility.

The hidden `runtime` module is internal to the Shine workspace. If you depend on it
directly, custom `FileSystemHost` implementations must be `Sync`. Build `LinkSpec`
with `format: LauncherFormat` in place of `native_cmd_literal_path` and
`live_launch_config`. If you construct `RuntimeContext` directly, review `launcher_root`,
`implicit_cache_categories`, `overlay_source` and `development_roots`. Use
`RuntimeContext::isolated` when its defaults fit. A frontend can supply a
`ConfigurationCheck` through `CoreRuntime::with_configuration_check` to recheck
its inputs after lock waits. `ShellManifestEntry` gains the same two fields as
the launcher receipt.

For custom hosts, populate `FileMetadata::unix_gid` with the observed numeric group
on Unix and `None` when unavailable. Implementations of
`PrivilegedFileSystemHost::create_app_file_in_state` now receive a final
`unix_gid: Option<u32>` argument. When supplied, preserve that group and the
reviewed mode on the replacement before publication.

Starting with 3.0.0-rc.2, callers of `runtime` must handle `SysProfilePhase::Login`
in exhaustive matches. `SYS_PROFILE_PHASES` now contains `Login`, `Pre` and `Post`,
in that order. Select phases by name instead of assuming a two-element array.
Only macOS Zsh supports login integrations. RC.1 and 2.14.2 reject Sys v2 presets
that declare the new phase.

App, Shell and Sys recovery reports now include `summary`. Check `private_files` on
App reports and `verify_systemd_resolved` on Sys reports. When the latter is true,
verify the active Ubuntu DNS rules separately. Restored files alone cannot confirm a
successful service restart.

Starting with RC.2, include `review_profile_scripts` when constructing
`SysRecoveryReportV1`. When true, offer a separate refresh preview for
the same configuration. Generated scripts can still reflect an interrupted
profile change, even if a retry only finished cleanup.

`SysInitPlanRequest` now takes `attached_only` for aggregate upgrade and `migrate`
for schema conversion. Set both to false for an explicit refresh. Generated scripts
are replaceable. Preserve original customizations during migration.
Use `review_sys_detach` and `detach_sys_approved` in place of `detach_account_sys_loaders`.
Set `SysManagedPlanRequest.skip_admin` to false for normal operation. Setting it to
true defers privileged changes after checking the selected resources together.

## Responsibilities

The crate owns captured runtime inputs, immutable preset snapshots, real/in-memory host ports,
App/Shell/Sys lifecycle orchestration, manifest models, shared resource-ownership primitives,
preset validation, persistence helpers, and the versioned frontend-neutral lifecycle result
envelope. It also owns the Phase 3 contract foundation for semantic security Plans, deterministic
source/state snapshot digests, permission resolution, exact Plan approval, versioned target-local
Preset permission declarations, and snapshot-scoped external-code trust grants. Workspace-internal pure planners assess App, Shell,
managed Sys lifecycle, exact Sys bootstrap, App refresh/artifact, and explicit Sys profile requests
from immutable Presets plus observation-only filesystem and split-DNS ports.

The Roadmap Phase 4 foundation keeps executable `ActionIrV1` separate from the security Plan.
Approved App install routes static Copy files with absent destinations or
backup-eligible unowned regular-file destinations through the action executor. Approved install and
upgrade also route unchanged, receipt-owned in-place static Copy replacement through
same-directory transaction rollback material. Ordinary removal of an unchanged, receipt-owned,
static Copy uses the same transaction path until receipt absence and its positive
journal commit marker are durable; when the receipt owns a fixed persistent backup, the action
restores that user file through a second fingerprint-bound rename. Forced removal of a
user-modified file uses a distinct action at the same static Copy boundary, stages the
modified bytes as fingerprint-bound rollback material, and reverses an optional backup restoration
until receipt commit. Administrator create, update, and removal reuse these actions, derive explicit
Administrator permission, hold the privileged-operation lock through receipt commit, and route
protected writes, moves, removals, and mode restoration through the host privilege port. Each
journal remains until its matching manifest receipt state is durable; a
fresh `app-recovery` Plan is required before removing or restoring unchanged transaction state.
JSON merge install/update/removal uses key-owned actions that preserve unrelated current values.
Static Copy and JSON destination relocation each replace one source receipt through a typed
two-destination transaction; JSON recovery restores/removes only the independently bound old/new
managed-key sets. Raw external Shell snapshot replacement now binds a category tree, deterministic
stage/rollback directories, selected command receipt transitions, and positive commit evidence in
the Shell journal. Embedded cache replacement binds only actual category file patches, and
lifecycle-rendered replacement/removal binds exact file identities plus every consumer receipt.
Live rendering shares the Shell lifecycle/recovery lock without creating an invocation journal.
Generators and remaining cache/snapshot uninstall, profile, and Sys resources retain their
existing executors and explicit rollback classifications until narrower contracts land.

Protected App, Shell, managed Sys, Sys bootstrap, App refresh/artifact, and Sys profile CLI
mutations review and freshly revalidate Plans. Existing dry-run behavior remains a separate
preview. Planning does not write, execute Preset code, request privilege, or apply system state.
Permission declarations, durable external-code trust, and one-shot Plan approval remain
separate contracts.
