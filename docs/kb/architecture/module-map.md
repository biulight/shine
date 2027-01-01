# Module Map

Use this map to find the owner of a command or behavior. It describes module responsibility, not
behavioral contracts; read [`invariants.md`](invariants.md) and [`data-flows.md`](data-flows.md)
before changing cross-module behavior.

Update this file when modules move, split, merge, or take on a different responsibility.

## Workspace layout

| Path | Responsibility |
|---|---|
| `Cargo.toml` | Workspace manifest and publishable `shine-cli` package root |
| `cli/` | Main `shine` binary plus its library crate |
| `cli/build.rs` | Embedded preset rebuild triggers, build metadata, and Windows MSVC executable stack reserve |
| `core/` | Reusable `shine-core` package with no CLI/Tauri dependency |
| `core/src/analysis/` | Read-only JS/TS source facts, bounded command-local cache and entry-specific declaration comparison; runtime integration tracked in [code analysis](code-analysis.md) |
| `core/src/digest.rs` | Raw SHA-256 and lowercase 32-byte digest encoding; each domain retains its own framing, versions, prefixes and validation |
| `core/src/lifecycle.rs` | Versioned frontend-neutral lifecycle result envelope and safe effect/status vocabulary |
| `core/src/analysis/` | Bounded pure JS/TS facts, dependency traversal, entry-specific declaration comparison and safe diagnostics |
| `core/src/runtime/code_analysis.rs` | Private command evidence, lock-external preparation, launcher admission and cancellation state |
| `cli/src/code_analysis.rs` | Shared safe analysis text for lifecycle review and explicit evaluation |
| `cli/src/generator_review.rs` | Global and targeted update output for captured generator inspections, including trust failures, affected files and analysis summaries |
| `core/src/plan.rs` | Versioned snapshot-bound security Plan, permission resolution, fingerprint, and approval contracts |
| `core/src/action.rs` | Versioned executable Action IR, constructors, opaque provenance and rollback DTOs |
| `core/src/action/contracts.rs`, `action/contracts/` | Exhaustive resource-family routing and domain validation/permission rules; incompatible input fails closed |
| `core/src/frontend.rs` | Versioned redacted Frontend Service contracts and inventory; `frontend/inspection.rs` owns observation-only ordinary inspection/shared report projection and separate trusted explicit evaluation; `frontend/review.rs` dispatches pure Plan review |
| `core/src/frontend/{operations,events}.rs` | Safe journal-state/recovery projection and explicit progress-event redaction; domain executors retain journal parsing and recovery decisions |
| `core/src/frontend/{bootstrap,read_only,trusted}.rs` | Shared source capture, restricted safe report facade, human review and one-shot approval, exact validation and lifecycle/recovery dispatch; `conformance.rs` checks adapter equivalence |
| `core/src/permission.rs` | Versioned target-local Preset permission declarations, normalization, and payload-free identity validation |
| `core/src/env.rs` | Strict structured Shell/App input declarations and derived environment permissions; separate string mapping protocol for launchers and `env run --with` |
| `core/src/trust.rs` | Versioned target-local external-code trust grants, exact matching, and stale-scope decisions |
| `core/src/runtime/mod.rs` | Doc-hidden runtime facade, `RuntimeContext`, configuration rechecks after lock waits and `RecoverySummary` shared by domain reports |
| `core/src/runtime/preset_tree.rs` | Directory-relative preset traversal and same-handle file observations for runtime capture and authoring |
| `core/src/runtime/bootstrap.rs` | CLI/UI-shared, host-backed external/overlay discovery and immutable snapshot construction |
| `core/src/runtime/file_claims.rs`, `guarded_io.rs` | Lifecycle reservations, native mirror checks and guarded host mutations |
| `core/src/runtime/host.rs` | Observation-only filesystem/split-DNS ports, `FileSystemHost` with a `Sync` bound, scoped operation-lock, process, privileged, and system mutation ports |
| `core/src/runtime/launcher.rs` | `LinkSpec` with an explicit launcher format, shared resource preparation, exact comparison, Host installation and ownership probes |
| `core/src/runtime/launcher/templates.rs` | Pure Unix/PowerShell/CMD launcher byte generation, quoting and legacy/current format reconstruction |
| `core/src/runtime/launcher/tests.rs` | Launcher consumer regressions against production Host APIs and prepared transaction resources; no parallel test-only filesystem implementation |
| `core/src/runtime/privileged_files.rs` | App privileged byte install/remove primitives, holding the admin lock through comparison, backup, mutation and failure restoration; callers retain approval, dry-run, force and non-privileged routing |
| `core/src/runtime/operation_lock.rs` | Persistent OS file locks and configuration-scoped App/Shell/Sys lifecycle serialization |
| `core/src/runtime/tests/` | Test-only runtime harness and regressions spanning domain modules; `lifecycle_concurrency.rs` covers receipt preservation and approval revalidation under contention |
| `core/src/runtime/tests/privileged_contracts.rs` | Shared App/Sys consumer regression probe delegates IO to InMemoryHost and checks guard lifetime across backup restoration, failure and cancellation |
| `tests/architecture.rs` | Workspace source checks across the CLI and Core crate boundaries |
| `core/src/runtime/tests/harness.rs`, `core/tests/runtime_boundary.rs` | Captured-input and virtual-state harnesses exercise production Frontend App/Shell inspection and assert read-only Host operations |
| `core/src/runtime/tests/refactoring_contracts.rs` | Cross-module App static/generator receipt preservation and Shell read-only interruption/recovery/retry contracts |
| `core/src/runtime/process_scope.rs`, `process_scope/windows.rs` | Unix process groups and terminal handoff, Windows suspended launch and Job cleanup for App scripts and CLI file groups |
| `core/src/runtime/review_path.rs` | Shared root-aware path identity encoding for planners and App/Shell/Sys action executors |
| `core/src/runtime/path_text.rs` | Preset snapshot key formatting, category-relative source path normalization, author-home path detection and Windows verbatim-prefix removal |
| `core/src/runtime/planner.rs` | Pure Plan request types and shared observation/permission accumulators; domain methods live in `planner/` |
| `core/src/runtime/planner/{app_plan,app_convergence,app_file_plan,app_stale_plan,app_specialized,app_code}.rs` | App lifecycle orchestration, per-file convergence, stale receipt assessment, refresh/artifacts and triggered code |
| `core/src/runtime/planner/app_file_plan/{generated,static_file}.rs` | Generated/static permission and step projection after the shared ownership preflight; captured facts remain local to one planning call |
| `core/src/runtime/planner/{shell_plan,shell_removal,shell_convergence,shell_profile}.rs` | Shell orchestration and separate removal, convergence and profile assessment phases |
| `core/src/runtime/planner/shell_convergence/{cache,snapshot,command}.rs` | Ordered category-cache, shared-snapshot/sibling-code and per-command convergence assessment; `command/rendered.rs` assesses rendered output before launchers |
| `core/src/runtime/planner/shell_removal/` | Observation-only launcher, rendered-file, receipt-bound cache and snapshot removal, then empty-directory cleanup |
| `core/src/runtime/planner/tests.rs`, `planner/tests/` | Shared in-memory fixtures and domain/contract-grouped planning, transaction, recovery and frontend regressions |
| `core/src/runtime/planner/{sys_managed_plan,sys_specialized,sys_support}.rs` | Managed Sys, bootstrap and profile planning with shared Sys observation helpers |
| `core/src/runtime/planner/approved.rs` | Lifecycle locks, fresh-plan approval revalidation and approved domain entry points |
| `core/src/runtime/planner/app_actions.rs` | Approved App factory with direct resource branches, exact step matching and ordered Action IR wrapping |
| `core/src/runtime/planner/app_remove_actions.rs` | Existing receipt-driven uninstall and stale-prune Action construction |
| `core/src/runtime/planner/tests/app_action_factory.rs` | Mixed resource order/identity/permission, Preserve/generator exclusion, typed relocation and late-state factory regressions |
| `core/src/runtime/planner/{observations,inputs,permissions,code_boundaries}.rs` | State/input capture, permissions, typed code-boundary assembly and Plan finalization |
| `core/src/runtime/app_change.rs` | Shared static App relocation eligibility used by Plan and Action IR construction |
| `core/src/runtime/action_executor.rs` | App journal/result/recovery models; `action_executor/` owns typed apply, commit, receipt and recovery phases |
| `core/src/runtime/action_executor/{authority,file_apply,relocation_apply,json_apply,removal_apply,commit}.rs` | Shared exact approval/IR/permission gate and resource-specific transactions with receipt-gated commit |
| `core/src/runtime/action_executor/commit/{action,files,json}.rs` | Borrowed App-only commit view, exhaustive dispatch and resource-specific rollback cleanup |
| `core/src/runtime/action_executor/{inspection,recovery_plan,recovery_apply}.rs` | Journal inspection, receipt-conflict recovery orchestration, ordered destination/rollback observation and approved reverse-order rollback dispatch |
| `core/src/runtime/action_executor/recovery_{plan,apply}_{file,json,relocation,removal}.rs` | Action-specific read-only recovery review and mutation handlers; rollback semantics remain domain-owned |
| `core/src/runtime/action_executor/{receipts,recovery_assessment,file_ops,journal_io}.rs` | Ownership predicates, exact live-state assessments, privileged path dispatch and durable journal IO |
| `core/src/runtime/shell_action_executor.rs` | Shell transaction contracts and shared resource observations |
| `core/src/runtime/shell_action_executor/receipt_changes.rs` | Named local previous/desired receipt handoffs and their existing payload-free V1 projection; persistence/validation stay at transaction owners |
| `core/src/runtime/shell_action_executor/action.rs` | Exhaustive borrowed Shell-only Action conversion and receipt-marker eligibility shared by journal validation, commit and recovery dispatch |
| `core/src/runtime/shell_action_executor/{apply,commit,journal_io,receipts}.rs` | Paired Action/payload preparation and application, receipt-gated commit and durable journal IO; `apply/prepare.rs` revalidates each resource before journal publication |
| `core/src/runtime/shell_action_executor/commit/tests.rs` | Mixed-resource commit preflight/cleanup, retry, marker eligibility and foreign-domain journal boundary regressions |
| `core/src/runtime/shell_action_executor/{recovery_plan,reviewed,recovery_apply}.rs` | Recovery orchestration, locked resource observations and preflight. `recovery_plan/` assesses each resource and `recovery_apply/resources.rs` checks each decision during rollback |
| `core/src/runtime/sys_action_executor.rs` | Legacy file removal and recovery, split-DNS, and explicit profile-sentinel actions; Sys receipt transition journal, exact rollback cleanup, and explicit recovery Plan/apply |
| `core/src/runtime/sys_action_executor/{action,resources,file_ops,split_dns,profile,observations,journal_io}.rs` | Borrowed Sys-only action view, resource dispatch, reviewed file moves and removals shared by recovery permissions and execution, per-file profile rollback, captured observations and durable journal IO |
| `core/src/runtime/trust.rs` | Derivation of App/Shell/Sys external-code requirements from immutable logical code inputs, resolved defaults, and declared permissions |
| `cli/src/trust.rs`, `cli/src/commands/trust.rs` | Owner-only trust-store persistence plus target-local and current-Preset batch `shine trust` workflows |
| `core/src/runtime/app_script.rs` | Per-invocation captured App script/helper materialization, fixed execution paths, and cleanup |
| `core/src/runtime/app.rs` | App models and typed content/generator states, install/refresh/uninstall, shared code-trust gate, embedded cache and manifest orchestration |
| `core/src/runtime/app/{generator,hooks,artifact}.rs` | Separate generator, post-lifecycle hook and artifact execution contracts; all script entries use the captured-category `app_script` seam |
| `core/src/runtime/app/execution_tests.rs` | Entry-point trust/no-effect gates, allowlisted process requests, generator limits/redaction, hook continuation and artifact I/O/failure regressions |
| `core/src/runtime/managed_json.rs` | Host-free top-level managed-key extraction, merge/remove/restore, comparison and stable subset hash/serialization shared by App assessment, planning, execution and recovery |
| `core/src/runtime/app/assessment.rs` | Snapshot-only content assessment and named install-preview/install/upgrade/evaluated-inspection generator policies |
| `core/src/runtime/app/inspect.rs` | Observation-only ordinary inspection, explicit generator evaluation adapter and pure inspection projection |
| `core/src/runtime/app/inspection_contract_tests.rs` | Production FrontendService inspection with status and lifecycle assertions in each independent scenario; fixtures seed receipts and bytes |
| `core/src/runtime/app/assessment_tests.rs` | Consumer regressions for generator assessment, inspection priority, approved lifecycle reports and last-known-good receipts |
| `core/src/runtime/app/outcome.rs` | Internal typed App file outcomes projected into the existing local report fields |
| `core/src/runtime/app/lifecycle/{install,remove}.rs` | App preparation, per-file apply/receipt commit and finalization; caller retains lifecycle lock and exact approval |
| `core/src/runtime/app/refresh.rs` | Direct orchestration of explicit refresh; per-file continuation and final receipt-before-hook completion under the approved caller |
| `core/src/runtime/app/refresh_selection.rs` | Shared pure generated-file selection and exact receipt admission for planning and execution; each caller retains fresh capture and error ordering |
| `core/src/runtime/app/cache.rs` | Cache boundaries and per-category cleanup scopes for App planning |
| `core/src/runtime/app/upgrade.rs` | Upgrade phases under the lifecycle lock; typed unjournaled/update/relocation completion retains transaction guards through receipt save and commit |
| `core/src/runtime/shell_launch.rs` | Shared locked Live rendering for Native and Bun, plus the typed Bun launch description |
| `core/src/runtime/app_metadata.rs` | App snapshot parsing and effective destinations, including legacy `shine-dest` compatibility and shared parent-component rejection |
| `core/src/runtime/shell.rs` | Shell models, lifecycle entry points, source-scoped Bun dependency policy, launcher, cache, profile, and manifest helpers |
| `core/src/runtime/profile.rs` | Shell profile rendering, sentinel handling and runtime-scoped mutation helpers; rendering tests live here, CLI mutation regressions enter approved lifecycle/completion owners |
| `core/src/runtime/shell/metadata.rs` | Snapshot-only metadata parsing, descriptions, explicit declarations, native discovery and platform/source admission; production owner for migrated description/discovery tests; no Host required |
| `core/src/runtime/shell/inspect.rs` | Observation-only Shell inspection orchestration, per-command evidence, pure changes/status projection and receipt-only records |
| `core/src/runtime/tests/shell_inspection.rs` | Read-only consumer regressions for Shell status/change ordering, missing presets, trust/conflicts and observation failures |
| `core/src/runtime/shell/{cache,rendered}.rs` | Ordered embedded-cache/source selection and rendered-resource preparation with shared-destination consistency; existing effect timing stays with lifecycle orchestration |
| `core/src/runtime/shell/delivery.rs` | Pure captured-input source layout and desired delivery shared by inspection, planning, launcher preparation and receipt construction |
| `core/src/runtime/shell/lifecycle.rs`, `shell/lifecycle/{deploy,remove,report}.rs` | Typed Shell deployment/removal phases and pure lifecycle reporting; preparation retains legacy effects |
| `core/src/action/shell_receipt.rs` | Typed launcher formats and binding checks shared by manifest reconstruction, Action IR and recovery. `ShellManifest::encode` in `runtime/shell.rs` selects the on-disk schema. |
| `core/src/runtime/sys.rs` | Managed Sys models, receipt assessment, legacy file removal and split-DNS primitives and run-manifest persistence/schema normalization; roundtrip tests use the approved planner facade |
| `core/src/runtime/sys/inspect.rs` | Observation-only managed receipt inspection and pure desired-versus-receipt details; installed-only inventory filtering belongs to FrontendService, with no detection probes |
| `core/src/runtime/sys/{lifecycle,transaction}.rs`, `sys/lifecycle/` | Current-item/receipt-only selection, preflight, resource execution, result persistence and fresh transaction preparation; approved facade retains the lifecycle lock |
| `core/src/runtime/sys_bootstrap.rs` | Sys v2 batch/item orchestration, preflight, post-detection, profile reconciliation and persistence |
| `core/src/runtime/sys_bootstrap/selection.rs` | Ordered explicit/profile/interactive/default selection without installation effects |
| `core/src/runtime/sys_bootstrap/provider.rs` | Named fixed provider invocation, platform admission, preview and administrator requirement |
| `core/src/runtime/sys_bootstrap/{detection,execution}.rs` | Captured-context presence probes and bounded installer execution/result classification respectively |
| `core/src/runtime/sys_dpkg.rs` | Shared observation-only dpkg status interpretation for bootstrap planning and detection |
| `core/src/runtime/sys_profile/` | Sys profile facade, composition and phase-sentinel/BOM handling in `compose.rs` and `blocks.rs` |
| `core/src/runtime/sys_profile/{files,reconcile,owner,detach,migration,inspection}.rs` | Phase publication, preimages, account ownership, removal, schema conversion and private diff projection |
| `core/src/runtime/validation.rs` | Stable V1 diagnostics/report facade and ordered all-platform validation orchestration |
| `core/src/runtime/validation/{source,permissions,destinations,sys}.rs` | Observation-only scope capture; target-local permission diagnostics; portable destination paths; snapshot-only Sys references and metadata |
| `core/src/runtime/metadata_diagnostic.rs` | Typed metadata error origins mapped to stable validation codes; message prose is not a classifier |
| `core/src/runtime/preset_migration.rs` | Immutable legacy compatibility assessment, safe metadata candidate generation, released-1.x fingerprints, and versioned content-free migration reports |
| `core/src/runtime/preset_migration/env.rs` | Migration-only legacy input conversion using explicit effective sensitivity; preserves entry mappings and shared platform contracts |
| `core/src/runtime/inspection.rs` | Typed App/Shell inspection status and structural change vocabulary |
| `core/src/runtime/recovery_check.rs` | File-only recovery checks for one runtime, including both App journals |
| `core/src/install/` | Core-owned transforms, EOL handling, host-required App manifest persistence and shared in-memory schema normalization, and host-neutral managed-file operations |
| `core/src/persist/output.rs` | Shared native output resolution, mirror reservations, lock checks and destination revalidation |
| `core/src/persist.rs` | Synced atomic replacement and no-clobber publication, shared exclusive rename for proxy files and managed Git checkouts on macOS and Linux, mode preservation, Windows write-through moves, and versioned TOML helpers |
| `core/src/persist/proxy_replace.rs` | Windows proxy replacement backup, exclusive recovery and retention of conflicting files |
| `presets/` | Embedded shell, app, and OS bootstrap assets |
| `skills/shine-preset-author/` | Portable AI workflow and kind-specific preset author references |
| `docs/manual/` | Default English public manual |
| `website/i18n/zh-Hans/` | Simplified Chinese public manual and UI locale |
| `docs/kb/` | Internal agent knowledge: invariants, flows, decisions, operations, lessons |

## CLI entry and routing

| Path | Responsibility |
|---|---|
| `cli/src/main.rs` | Process entry, Clap parsing, early completion and Tokio setup |
| `cli/src/dispatch/` | User and execution view selection, `before_config.rs` owns initialization-free routing, domain modules own App/Shell/Sys/Env/Preset dispatch, and `tests.rs` owns parser/routing regressions |
| `tests/cli_dispatch.rs`, `tests/cli_dispatch/` | CLI integration tests with cross-project upgrade (`stage42`) and Unix self-uninstall profile checks in the same test binary |
| `cli/src/lib.rs` | Library module tree; exposes handlers that require lib-level tests |
| `cli/src/commands/cli.rs` | Root Clap parser and top-level argument types |
| `cli/src/commands/*.rs` | Domain subcommand enums and argument types |
| `cli/src/shim.rs` | Canonical `install`/`uninstall <TARGET>` routing and bare-category ambiguity checks |
| `cli/src/init.rs` | `shine init` project-local `shine.config.toml` creation |
| `cli/src/completion.rs` | Static and dynamic shell completion before ordinary CLI initialization |
| `cli/src/list.rs` | Stable installed-list/update/status entry points and the status Shell-attention output boundary |
| `cli/src/list/{query,projection,render}.rs` | Ordered observations and named local query results, pure row grouping/pending/action projection, and terminal/diff presentation |
| `cli/src/info/` | Canonical target resolution, installed data collection, and diff rendering |
| `cli/src/path_display.rs` | Home-relative terminal paths and display-only logical filesystem permission labels |
| `cli/src/colors.rs` | Terminal color helpers |
| `cli/src/output.rs` | Shared command output mode, label control-character escaping and rendering support |
| `cli/src/presentation.rs` | CLI-private lifecycle events, writer-backed terminal renderer, and interaction ports |
| `cli/src/core_runtime.rs` | CLI settings and embedded-byte supply into the shared host-backed runtime bootstrap and Frontend Service construction; tests cover live overlay readers versus captured snapshots and review authority |
| `cli/src/lifecycle_plan.rs` | Default-No/non-TTY approval policy, input identities and batch prevalidation; retains the public review adapter |
| `cli/src/lifecycle_plan/configuration.rs` | Private configuration revisions and file rechecks after lifecycle lock waits |
| `cli/src/lifecycle_plan/render.rs`, `render/` | Pure Plan display with install summaries, compact/detailed/bootstrap layouts, permissions, code boundaries, labels and blocked-plan diagnostics (`blocked.rs`) |
| `cli/src/lifecycle_plan/prepared.rs` | Private reviewed-request handoffs, named three-domain upgrade prevalidation and consuming typed report execution; Core retains fresh approval checks |
| `cli/src/lifecycle_plan/prepared/tests.rs` | Batch shape/domain rejection before capture, all-domain prevalidation before execution and apply-time revalidation regressions |
| `cli/src/lifecycle_plan/classification.rs` | Terminal-only typed grouping of unchanged Plan steps, routine notices and conservative unknown-diagnostic fallback |
| `cli/src/platform.rs` | Platform classification shared across command domains |
| `cli/src/privilege.rs` | Cross-platform administrator/elevation orchestration |
| `cli/src/proc.rs` | Small domain-neutral subprocess helpers |
| `cli/src/persist.rs` | Core persistence exports and guarded Task, Trust and Broker registry locks |
| `core/src/shell_quote.rs` | POSIX and PowerShell literals and the shared Windows PowerShell process template for Shell and proxy launchers |
| `cli/src/shell_quote.rs` | Copy-paste-safe program and argument display policy over Core literal encoding |
| `cli/src/version.rs` | Version string formatting |

### Command routing table

| Top-level command | Handler |
|---|---|
| `shell list/info/install/uninstall/recover` | `cli/src/shells/` |
| `app list/install/uninstall` | `cli/src/apps/` |
| `install/uninstall <TARGET>` | `cli/src/shim.rs` → `apps/` or `shells/` |
| `list [--available [KIND]]` | `cli/src/list.rs` or scoped list handlers |
| `info <TARGET>` | `cli/src/info/`; explicit system items delegate to `sys/` |
| `app artifact apply/remove <app-id>` | `cli/src/apps/build.rs` |
| `app refresh <app-id> [file]` | `cli/src/apps/refresh.rs` |
| `app recover` | `cli/src/apps/recovery.rs` → Core explicit recovery Plan/apply |
| `shell recover` | `cli/src/shells/recovery.rs` → Core explicit Shell transaction recovery Plan/apply |
| `sys recover` | `cli/src/sys/recovery.rs` → Core explicit managed Sys recovery Plan/apply |
| `cli/src/sys/inspection.rs` | Shared live Sys observations and safe differences for list, info, update and refresh |
| `sys list/info/bootstrap/enable/disable/refresh/detach` | `cli/src/sys/` |
| `theme sync` | `cli/src/theme/` |
| `clear serve` | `cli/src/legacy_serve.rs`; config-independent retired user-service cleanup |
| `state check`, hidden `__maintenance-worker` | `cli/src/maintenance/` handles advisory scheduling, scoped cache and detached probes. Only explicit checks call `RecoveryChecks::inspect` for the selected runtime. |
| `env ...` | `cli/src/env/` plus `cli/src/secret/` |
| `preset export/copy/link/unlink/overlay` | `cli/src/preset_commands.rs` |
| `preset new/validate/lint/plan/test/pack` | Kind template handlers plus the `cli/src/preset_{validation,lint,authoring,test,pack}.rs` adapters |
| `preset migrate [PATH]` | `cli/src/preset_migration.rs` orchestrates `preset_migration/{discovery,assessment,render,apply}.rs`: read-only inputs, same-scope validation, report/diffs, source rechecks/private backup/atomic edits |
| `preset pull`, `update --pull`, `upgrade --pull` | `cli/src/git_pull.rs` plus top-level routing |
| `init` | `cli/src/init.rs` |
| `self install/upgrade/uninstall` | `cli/src/self_install.rs` facade → `self_install/{binary,program,release,receipt,uninstall}.rs`, `cli/src/update_check/` |
| `update [TARGET]`, `upgrade [TARGET]` | `self_install/{update,config_upgrade}.rs`; untargeted review includes Shell, App, managed Sys and attached Sys startup |
| `state migrate` | `cli/src/state.rs` plans and publishes the batch. `cli/src/env/proxy/migration.rs` reviews historical settings and verifies selected project disable conversions. |
| `ssh ...` | `cli/src/ssh/mod.rs` |
| `local download/upload/status` | `cli/src/ssh/remote_client.rs` |
| `task save/run/list/info/delete`, `run <NAME>` | `cli/src/task/` |
| `completions` | `cli/src/main.rs` with `clap_complete` |

## App installation

| Path | Responsibility |
|---|---|
| `cli/src/apps/mod.rs` | App scaffolding, handler re-exports and Core-backed destination tests |
| `cli/src/apps/install.rs` | Core App-install request adapter and terminal rendering |
| `cli/src/apps/uninstall.rs` | Core App-uninstall request adapter and terminal rendering |
| `cli/src/apps/upgrade.rs` | Core App-upgrade request adapter and terminal rendering |
| `cli/src/apps/info.rs` | App list/info status |
| `cli/src/apps/report.rs` | Install/uninstall outcome formatting |
| `cli/src/apps/metadata.rs` | Compatibility re-exports of Core App metadata types |
| `cli/src/apps/refresh.rs` | Core explicit-generator-refresh adapter |
| `cli/src/apps/recovery.rs` | Core explicit App operation recovery Plan/apply adapter |
| `cli/src/apps/build.rs` | Core artifact apply/remove adapter |
| `cli/src/install_core/file_ops.rs` | Test-only compatibility coverage for Core host-backed copy, backup, and restore primitives |
| `cli/src/install_core/manifest.rs` | Compatibility re-export of Core-owned `app-manifest.toml` types |
| `core/src/install/` | App manifest, file ownership primitives, `jsonc-to-json`/`template`, and EOL helpers |
| `core/src/install/json.rs` | Sorted pretty JSON output with exact numeric values for JSONC conversion and managed App files |

`install_core` retains CLI manifest aliases and test-only file-operation compatibility coverage;
execution primitives and transforms live in `core/src/install/`.

## Shell deployment

| Path | Responsibility |
|---|---|
| `cli/src/shells/mod.rs` | Shell types, shared accessors, handler re-exports |
| `cli/src/shells/deployment.rs` | Hidden live-render and single-process Live Bun launch adapters |
| `cli/src/shells/install.rs` | Core category/command install and upgrade adapter |
| `cli/src/shells/recovery.rs` | Core explicit Shell transaction recovery Plan/apply adapter |
| `cli/src/shells/uninstall.rs` | Category/command uninstall results with sibling/cache and foreign-launcher protection |
| `cli/src/shells/links.rs` | Conflict reporting and category-specific repair guidance for preset/rendered sources |
| `cli/src/shells/report.rs` | Shell list/install/uninstall/upgrade reporting |
| `cli/src/shells/metadata.rs` | Compatibility re-exports of Core Shell metadata types |
| `cli/src/sentinel.rs` | Shared sentinel-block primitives used by shell and sys profiles |

## System configuration

| Path | Responsibility |
|---|---|
| `cli/src/sys/commands.rs` | Sys list/info rendering, exact bootstrap selection, and approved Core bootstrap Plan adapter |
| `cli/src/sys/detect.rs` | OS and Linux distribution detection |
| `cli/src/sys/managed.rs` | Managed-resource apply/update/remove/upgrade and structured result adapters |
| `cli/src/sys/model.rs` | Compatibility re-exports of Core Sys models |
| `cli/src/sys/selection.rs` | Selected-item terminal formatting only |
| `cli/src/sys/execution.rs` | Bootstrap reporting and proxy environment |
| `cli/src/sys/render.rs` | System command presentation helpers |
| `cli/src/sys/profile_commands.rs` | Individual Shell integration enable/disable and rendering |
| `cli/src/sys/refresh.rs` | Item routing, live checks, protected diff output, refresh, detach and migration review |
| `cli/src/sys/recovery.rs` | Core explicit managed Sys operation recovery Plan/apply adapter |

## Configuration, presets, and runtime state

| Path | Responsibility |
|---|---|
| `cli/src/config/mod.rs` | `Config` model and accessors; installed-Shell path and env-source lookup helpers are test-only |
| `cli/src/config/discovery.rs` | Invocation paths, user source priority and nearest project discovery |
| `cli/src/config/load.rs` | User settings, execution fields, legacy restrictions and create-only initialization |
| `cli/src/config/identity.rs` | Runtime-relative user identity paths, historical comparison and per-invocation confirmation |
| `cli/src/config/save.rs` | Atomic, comment-preserving user configuration saves |
| `cli/src/config/env_layer.rs` | Env value parsing, removed-file diagnosis and override persistence |
| `cli/src/config/env_resolution.rs` | Raw six-layer env resolution, input snapshots and independent value/description provenance |
| `cli/src/config/env_write.rs` | Directed Env write plans, preflight, context and snapshot checks |
| `cli/src/config/write.rs` | Runtime configuration lock, target binding and guarded publication across one or more files |
| `cli/src/presets.rs`, `cli/src/presets/` | Embedded asset selection, prefix copy and output publication. `overlay.rs` owns directory-relative source reads. `destinations.rs` resolves export name collisions on the target filesystem. |
| `cli/src/preset_commands.rs` | Shared `preset new` template writing and success messages, plus copy/export/link/unlink/overlay commands. App, Shell and Sys own the template contents. |
| `tests/builtin_presets.rs`, `tests/builtin_presets/` | Built-in preset contracts: inventory, App destinations, Shell scripts, Sys Plans and public capability-document parity through production interfaces |
| `tests/source_package.rs` | Cargo source-package include-policy regression with required files and dependency-tree sentinels |
| `cli/src/preset_validation.rs` | Core validation report text/JSON rendering and exit mapping; golden tests consume production reports without a duplicate aggregator |
| `cli/src/preset_lint.rs` | Core author-quality lint report rendering and strict-CI exit mapping |
| `cli/src/preset_authoring.rs` | Hypothetical authoring-plan text/JSON rendering and platform mapping |
| `cli/src/preset_test.rs` | Declarative fixture report rendering and failed-case exit mapping |
| `cli/src/preset_pack.rs` | Deterministic bundle report rendering and explicit atomic output write |
| `cli/src/preset_schema.rs` | Live Clap help plus Core-generated authoring schema reference rendering |
| `core/src/runtime/authoring.rs` | Same-snapshot static validation and synthetic-host App/Shell/Sys authoring reports |
| `core/src/runtime/lint.rs` | Same-snapshot cross-platform author-quality, portability, and permission-minimization diagnostics |
| `core/src/runtime/fixture.rs` | Versioned `shine.test.toml` parsing and structured authoring-report assertions |
| `core/src/runtime/pack.rs` | Bundle manifest, reproducible tar.gz bytes, and source-tree pack policy |
| `core/src/runtime/schema.rs` | Generated JSON Schemas for authoring reports, fixtures, and bundle manifests |
| `cli/src/git_pull.rs`, `cli/src/git_pull/{binding,recovery}.rs` | FF-only pulls, managed checkout verification, local reference evidence for proxy launch, same-source mirroring, staged Git rebinding and local recovery |
| `cli/src/state.rs` | Shared migration preview and apply plan, recovery dependency checks, cache cleanup, project and Workspace edits, final user schema update |
| `cli/src/status.rs` | App inspection-to-terminal row adapter and stable row re-exports; no independent test-only App status engine |
| `cli/src/status/shell.rs` | Pure Shell inspection-to-row projection, stable command selectors/targets and typed CLI status priority |

Config discovery priority is documented as a behavioral contract in
[`data-flows.md`](data-flows.md#config-discovery) and
[ADR 0005](../decisions/0005-config-discovery-priority-chain.md).

## Environment and secrets

| Path | Responsibility |
|---|---|
| `cli/src/env/mod.rs` | `[env]` configuration and substitution core |
| `cli/src/env/commands.rs` | Env CRUD and secret command handlers |
| `cli/src/env/live_bun.rs` | Receipt-prepared Bun execution, declared env injection, and direct-child Unix signal relay |
| `cli/src/env/workspace.rs` | Stable workspace handler facade, discovery and shared path/source resolution |
| `cli/src/env/workspace/{model,dotenv}.rs` | Workspace/source/cache DTOs and validation; dotenv import/export, portable quoting and private/no-clobber publication |
| `cli/src/env/workspace/{sealing,compilation,cache}.rs` | Snapshot-bound sealing, ordered source compilation, policy-bound cache lookup and checked publication for both formats |
| `cli/src/env/workspace/{broker_snapshot,run}.rs` | Immutable broker capture/release and local child environment/execution orchestration |
| `cli/src/env/workspace/{tests,hybrid_snapshot_tests}.rs` | Existing workspace/source, dotenv, plaintext-lifetime and hybrid snapshot regressions |
| `cli/src/env/workspace/source_payload.rs` | Shared sealed-declaration and decrypted-key validation with zeroizing plaintext ownership; sealing retains its separate pending-source decoder |
| `cli/src/env/workspace/sources.rs` | Pure ordered plain/secret declaration precedence shared by local compilation, export and broker release |
| `cli/src/env/workspace/values.rs` | Owned environment maps with redacted diagnostics and cleanup on replacement, error and cancellation |
| `cli/src/env/workspace/file_groups.rs` | Version 3 binary selection, seal/verification, export and scoped release; typed operations and preview streams preserve preflight and output contracts |
| `cli/src/env/workspace/file_groups/filesystem.rs` | Root-constrained paths, snapshots, Git exclusions, shared locks, owned-file cleanup and persistence |
| `cli/src/env/workspace/file_groups/platform.rs` | Native private creation, file identity, cancellation, and Unix/Windows command supervision |
| `cli/src/env/catalog.rs` | Known variable metadata |
| `cli/src/env/identity.rs` | age identity generation and recipient inspection |
| `cli/src/env/upgrade.rs` | Compatibility entry point returning an empty report; Shell and App upgrades own template updates |
| `cli/src/env/proxy.rs`, `cli/src/env/proxy/{launcher,rules,transaction}.rs` | Transparent proxy execution, launcher ownership, user and project rule resolution, targeted TOML edits, locked management and rollback |
| `cli/src/env/proxy/authorization.rs` | Per-command receipt formats, mapping normalization and target/grant consistency checks |
| `cli/src/env/proxy/values.rs` | Bound proxy scope selection, unattended identity checks and prepared values for launch-time verification |
| `cli/src/env/proxy/publication.rs` | Test-only proxy write failures, killed writers and restart probes |
| `tests/proxy_protocol.rs` | POSIX launch protocol, argument fidelity and isolated downgrade matrix with an explicitly supplied trusted historical CLI |
| `cli/src/env/broker.rs`, `env/broker/{model,policy,store,commands}.rs` | Stable broker facade/DTOs, pure exact policy matching, private locked persistence and CLI commands; `env/mod.rs` owns reserved SSH keys |
| `cli/src/secret/mod.rs` | Backend-independent tagged ciphertext router |
| `cli/src/env/workspace/local_cache.rs` | Personal hybrid preference, single-backend selection, hybrid cache records and shared encrypted cache payloads, excluded from broker snapshots |
| `cli/src/secret/hybrid.rs` | Versioned authenticated GPG/age envelope and local selection |
| `cli/src/secret/gpg.rs` | GPG backend and exact hybrid public-recipient resolution |
| `cli/src/secret/age.rs` | age and Secure Enclave backend |
| `cli/src/secret/exec.rs` | Private ciphertext staging, identity-checked cleanup and subprocess helpers |

## SSH

| Path | Responsibility |
|---|---|
| `cli/src/ssh/mod.rs` | System-ssh facade, forwarding resolution, session setup, child supervision and cleanup |
| `cli/src/ssh/{arguments,command}.rs` | Named parsed SSH operands, unchanged option-order/transport argv rules, and pure POSIX/encoded-PowerShell remote command construction |
| `cli/src/ssh/session_context.rs` | Trusted reconnect arguments, local session state and receiving-side transfer checks |
| `cli/src/ssh/protocol.rs` | Transfer and log-relay wire frames |
| `cli/src/ssh/agent.rs` | Local listener and tracked connection-task lifetimes |
| `cli/src/ssh/agent/connection.rs` | Handshake, exact session-token checks, status and broker request routing; secret-response zeroization |
| `cli/src/ssh/agent/transfer.rs`, `transfer/{argv,relay}.rs` | Operand resolution/tool fallback/preview, pure trusted-context argv construction, and child/process-group supervision |
| `cli/src/ssh/remote_client.rs` | Remote-side `shine local` handlers |
| `cli/src/ssh/broker.rs` | Frozen session authorization, nonce claims, operation serialization and confirmation/decryption/enrollment orchestration |
| `cli/src/ssh/broker/interaction.rs` | Private interaction port, local TTY pause/restore/display/confirmation and owning confirmation guard; no policy or secret authority |

See [`data-flows.md`](data-flows.md#ssh-environment-forwarding),
[`invariants.md`](invariants.md#ssh-transfer), the
[transfer PRD](../../ssh-local-transfer-prd.md), and the
[secret-broker PRD](../../ssh-secret-broker-prd.md) before changing this subsystem.

## Other domains

| Path | Responsibility |
|---|---|
| `cli/src/task/mod.rs` | Personal command registry handlers and direct argv execution |
| `cli/src/task/manifest.rs` | `tasks.toml` model and persistence |
| `cli/src/theme/` | Terminal theme detection and synchronization |
| `cli/src/update_check/` | Release lookup, cache, notification, and binary upgrade |
| `cli/src/self_install.rs` | Stable handler facade for update, self-upgrade, local installation and configuration upgrade |
| `cli/src/self_install/update.rs` | Configuration/release update checks with their existing separate error policies |
| `cli/src/self_install/release.rs` | Release installation result rendering and best-effort local binary synchronization |
| `cli/src/self_install/program.rs` | Exclusive executable staging and identity-checked cleanup for installation and upgrades |
| `cli/src/self_install/binary.rs` | Local binary publication, destination persistence, synchronization and existing elevation policy |
| `cli/src/self_install/config_upgrade.rs` | Target/aggregate configuration upgrade routing, review, preparation, execution and rendering |
| `cli/src/self_install/config_upgrade/summary.rs` | Named target summary and domain-specific counters; display data carries no approval authority |
| `cli/src/home.rs` | Sudo-aware home discovery and path expansion |
| `cli/src/test_support.rs` | Shared process-state restoration guard, approved virtual Core installation fixtures and test-only presentation event recorder |

## Embedded preset tree

| Path | Contents |
|---|---|
| `presets/shell/` | Shell commands/functions, including native and Bun runtimes |
| `presets/app/` | Managed application configuration, generators, hooks, and artifacts |
| `presets/sys/macos/` | macOS bootstrap manifest, scripts, and profile fragments |
| `presets/sys/ubuntu/` | Ubuntu bootstrap manifest, scripts, and profile fragments |
| `presets/sys/windows/` | Windows bootstrap manifest and PowerShell profile fragments |

Authoring rules and verification live in [`../preset-authoring.md`](../preset-authoring.md).

## App secret files and file release

| Path | Responsibility |
| --- | --- |
| `core/src/runtime/secret_files.rs` | Declaration/mapping validation and immutable file-release contracts |
| `core/src/runtime/secret_files/managed.rs` | Secret ownership, preparation, mutation and recovery |
| `core/src/runtime/planner/app_secrets.rs` | Read-only secret Plan contributions |
| `cli/src/apps/secret_files.rs` | Native private I/O and local/broker decryption provider |
| `cli/src/ssh/file_broker.rs` | Bounded file transport, exact file policies and authoring commands |
