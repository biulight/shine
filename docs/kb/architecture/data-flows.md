# Data Flows

End-to-end flows that span multiple modules and are not visible in any single file. For module
ownership and the per-command routing table, see [`module-map.md`](module-map.md) — this file only
records the cross-module sequences and their gotchas.

## Managed App secret files

Effective overlay snapshot → metadata v3/workspace v3 mappings → ordinary auxiliary file plan
plus distinct secret-resource plan → approval → target/parent access preflight → explicit-needed-file decryption (local provider or
policy-matched SSH broker) → fresh approval recheck → private per-file journal/rename/create/receipt
commit → unchanged rollback cleanup. Ordinary lifecycle hooks receive only changed-category
status. Read-only inspection passes no plaintext into presentation. File export shares release
requests and crypto but retains exclusive creation and no App receipt. See [ADR 0158](../decisions/0158-managed-app-secret-files-and-file-broker.md).

For installed categories, inspection and planning share destination conflict, ownership and
source-version checks. Without a private receipt, disabled automatic decryption means manual
export. When enabled, the native observer checks path presence without reading plaintext.
An absent target needs creation. An existing one needs verification after approval, with no
write predicted before comparison. Switching automatic decryption off retains existing ownership.

## Workspace secret file groups

Only explicit groups allow a run or seal preview. Reject ordinary run with `--dry-run`
and ordinary seal with any group-only option before dispatch (ADR 0110).

Version 3 workspace + explicit groups + mode → root-constrained mappings → metadata/Git preflight
→ shared path locks → captured workspace and file bytes → existing tagged binary crypto.
Overlap checks and lock hashes share Unicode canonical-decomposition and case-folded path keys;
this includes the workspace definition and absent mapping paths.
Check the declared temporary directory before creating the lock directory. Keep its
resolved destination and recheck the original spelling with the held locks during sealing.
Git preflight reads the complete repository index as NUL-delimited paths and compares the same
case/Unicode keys against the repository-relative target, even from a nested working directory
or when the tracked working file has been deleted.
Sealing prepares all ciphertext. After syncing each private stage, repeat mapping and Git
checks before comparing the plaintext, selected Workspace, policy, locks and old destination.
Read back the stage through its creation handle and compare the exact bytes and length
with the generated ciphertext. Drop the handle after the path identity check for Windows
publication. Poll cancellation between files, keeping the final checks and publication
of each file synchronous.
For optional plaintext removal, compare each written source with the generated ciphertext
before decrypting it. Verify all round trips before starting deletion. Recheck the written
files, policy, locks and current plaintext before each removal. There is no multi-file transaction
or automatic build writeback.

Run and dry-run first validate every `--with` target and select its encrypted or plaintext source
from the active config, preferring the encrypted entry. After the dry-run return, review
explicit identities with both projects' inputs before intercepting signals or taking locks.
Under the locks, repeat preflight and capture the selected file ciphertexts. Before automatic
hybrid selection, require at least one present source if `env.files` is nonempty. Check the
captured sources for unsealed declarations and malformed hybrid envelopes. Freeze one choice
for Workspace values and files. A hybrid file alone does not change the environment
cache policy. Resolve explicit values with the user preference.
Run rechecks inputs and creates private absent targets with an ownership
guard. It supervises the child process group
or Windows Job Object, cleans owned files by handle identity and owned empty directories, drops locks
and captured inputs, then propagates the child status. Preparation cancellation drops guards.
Existing/replaced targets are never automatically adopted. Metadata-only dry-run stops before
password tools and writes. Cleanup compares metadata-only path identity with the held ownership
handle, so Unix read-permission changes do not strand an unchanged owned file. A child-deleted
target is already cleaned after boundary checks; continue cleaning other mappings and retain the
child status. Replacement files/directories/links and non-absence errors still fail cleanup. Binary age decrypt
inherits stderr only for required phone QR or explicitly requested phone messages; ordinary captured
diagnostics are discarded. Binary encryption owns the child through concurrent pipe I/O and wait,
terminating and reaping on pipe failure or output overflow.
Persistent export uses the same selection, preflight, shared locks and captured binary decryption,
without compiling env sources or launching a child. After all decryption and snapshot checks succeed,
exclusive private creation writes/syncs each absent target under an owned-object rollback guard.
Yield between writes so controlled cancellation drops the guard. Recheck inputs throughout writes
and target identities before relinquishing cleanup responsibility. Success retains files/directories;
errors attempt rollback and report possible residue without deleting replacements. Existing targets
remain a conflict for later export/run. There is no cross-file transaction or crash recovery.
See [ADR 0112](../decisions/0112-persistent-workspace-secret-file-export.md).
See [ADR 0110](../decisions/0110-workspace-secret-file-groups.md).

## Pure security Plan assessment

`shine-core::plan` defines the Phase 3 approval contract used by protected mutation.
`runtime::planner` consumes one immutable `PresetSnapshot`, a validated App/Shell/managed Sys,
exact Sys bootstrap, App refresh/artifact, or Sys profile request, captured runtime inputs,
manifests, receipts, and live resource observations. It emits
ordered semantic steps plus derived permissions, optional author capability statements, and typed
code boundaries. Missing environment/elevation contracts, uncomputable structured requirements, or
a blocked step make the Plan non-ready. Planning cannot invoke host mutation or
Preset code, and its output carries no content, env values, secret plaintext, raw errors, or raw
command arguments.

The lifecycle preset digest hashes sorted logical paths, bytes, captured executable flags and
trust layers within App, Shell and Sys category trees. The checkout root and files outside
those trees stay out of that digest. Native runtime capture skips their contents before
opening files. Configuration and source identity have separate checks. Target selection from immutable request/Preset input occurs before
host-state reads. Filesystem and split-DNS observation traits expose manifests, receipts, live
resources, launchers, and system state without exposing write/process/privileged/apply methods.
Planners hash every outcome-affecting observation using the same framed SHA-256 builder. Plain env
values contribute hashes; secrets contribute only caller-supplied opaque handles or versions.

```text
validated target + immutable Preset snapshot
    → observation-only manifest/receipt/live-state capture
    → ownership and lifecycle assessment
    → derive typed effects + retain optional author statements
    → classify triggered unisolated code and evaluate target trust
    → ordered payload-free PlanV1 + state/Preset digests
```

Generator, hook, artifact, Shell delivery, bootstrap, and profile-code triggers are modeled as
unisolated code boundaries plus conservative semantic steps. Classification never depends on an
author's `opaque_code` field. App assessments record typed triggered entry kinds; a static filename
beginning with `generator:`, `hook:` or `artifact:` is ordinary data, not a code trigger.
Code is never run during planning and missing or stale target-scoped
trust remains a blocker for external code delivery/execution. A supported receipt can drive uninstall after source
disappearance, but cannot recreate missing teardown code.
Planner and App/Shell/Sys action executors share `review_path` root-aware filesystem identity
encoding. CLI display translates those identities only after exact permission/provenance matching;
the displayed path is never used to grant access or compute an approval.
Typed filesystem operations also record exact presentation-purpose groups. The CLI summarizes
uniquely attributed installation, maintenance and recovery material in ordinary ready Plans;
user destinations, ambiguous entries, blocked Plans and recovery reviews stay explicit. All
Security Plan commands accept `--verbose`; the display preference is scoped to the command future
and never changes the execution request. Full permissions and purpose groups remain fingerprint-bound
(ADR 0094). `lifecycle_plan/render.rs` is a display-only facade over compact, detailed and
bootstrap layouts, permissions, code boundaries and labels. Ready default bootstrap review uses a
numbered installation/command/script table, attributed Attention notices and grouped ordinary built-in
code boundaries. Bootstrap Update steps mean detected software, so review separates skipped installers
with retained trust requirements from Execute steps; profile delivery remains distinct. This projection
does not change Core boundaries or preflight trust checks. Other permissions and exceptional code remain explicit; verbose and blocked review stay
expanded, and incomplete attribution falls back to the full detailed review (ADR 0171).
Ordinary built-in Shell installation can project a task summary when all concrete effects have
consistent typed attribution; overlapping maintenance attributions may describe the same cache
write. Source, commands, user destinations and recovery backup paths stay visible. Plain environment
requirements add a sorted, deduplicated names-only row; secret requirements and other exceptions
retain expanded review (ADR 0160). No rendering module creates approval or changes the reviewed Plan
(ADR 0126).

Before ordinary upgrade dispatch can initialize configuration or run advisory/release checks, a
read-only load and Core review test complete upgrade convergence. Compatibility, target resolution
and planning use one [captured source](../../../cli/src/core_runtime.rs). On convergence the CLI
reports the result and applicable Preset, configuration and Sys notices without approval,
preparation, locks, journals or execution. Full Plan rendering remains available. Work, blockers,
preservation or failed observations fall through silently to normal dispatch, which recaptures
inputs and owns the notices. Explicit `--pull` retains its separate synchronization (ADR 0153).

For `upgrade --skip-admin`, profile selection and App filtering share a snapshot within each
route. A privileged App batch requires a complete inventory. Selection requires a ready
preview except when an unsupported administrator JSON transfer is the only blocker.
Defer all linked categories under `--prune-stale` and explain that limitation once.
The blocked preview can never be approved. Review the
remaining categories in [one App Plan](../decisions/0238-filtered-app-upgrade.md).
An installed category without declarations for this platform still receives stale review.
Explicit targets require an available Preset. Sys verifies ownership before filtering.
If every remaining Plan converges and no personal key needs review, report skips once and
stop. Otherwise normal dispatch repeats selection and verifies fresh permissions before preparation.
Report cache writes as maintenance without triggering file hooks or counting user file updates.

Before reporting convergence and at review, preparation and apply, the CLI verifies the
[loaded configuration inputs](../decisions/0190-user-management-and-lifecycle-inputs.md).
A private revision binds the active path and each selected file's path, presence and digest.
The revision also binds selected preset paths, their resolved directories and the resolved
runtime path. All domains share the [first observed runtime directory](../decisions/0206-runtime-directory-and-held-locks.md).
Core checks the held native lock handles against their current paths after waits and before
guarded writes. Before dispatch
and under domain locks, the CLI [rechecks the sources and grants](../decisions/0201-lifecycle-inputs-after-lock-waits.md)
behind the prepared runtime. Core repeats the check after private path locking, after
App secret preparation and when a new transaction waits for the privileged lock.
The displayed config snapshot still identifies only the active file.

CLI review creates approval for one exact ready Plan. Apply deliberately follows:

```text
capture current source/state → regenerate Plan → match approved fingerprint + permissions
    → execute existing Core lifecycle → return LifecycleResultV1
```

App, Shell, managed Sys install/upgrade/uninstall, exact Sys bootstrap, App refresh/artifact, and
Sys profile enable/disable route through this flow. Untargeted `shine upgrade` plans the three
lifecycles plus changed, attached Sys startup phases, displays only scopes needing review by default, confirms once when there are actions,
and prevalidates the batch before protected mutation starts. `lifecycle_plan/prepared.rs` first
checks the complete Shell/App/managed-Sys upgrade batch shape, then captures and validates each
runtime in that same order. Named one-shot domain handoffs replace positional vector extraction;
adapters consume them and receive their domain's typed Core report. The shared managed-Sys adapter
still accepts its existing install/remove paths through a separate managed-Sys handoff. Neither
handoff construction nor prevalidation replaces Core's fresh apply-time Plan/permission gate
([ADR 0123](../decisions/0123-typed-upgrade-handoffs-and-launcher-tests.md)).
At the first planned create, update, remove or execute step, the domain's full input check also
[reobserves the other Plans](../decisions/0202-first-action-upgrade-batch.md) using prepared
analysis. A contended first action repeats the current domain check as well. Subsequent actions
retain per-resource checks without replaying the initial batch. The Shell planner passes approved
rendered-file identities to the transaction for comparison after the operation lock.
On an execution error the CLI identifies
the stopping domain and earlier domains with retained changes.
The `self_install.rs` facade delegates configuration orchestration to `self_install/config_upgrade.rs`;
Update checks (including explicit generator evaluation), release installation and local binary
publication have separate owners.
Sys target syntax and incompatible flags are checked before loading the runtime or pulling
sources. Compatibility checks precede Shell/App/Sys review, prevalidation and execution.
Target routes normalize App/Shell file/command suffixes to categories and limit stale pruning
to App. Selector parsing preserves literal category whitespace
before matching; blank-operand rejection does not trim nonblank identities. The private
`TargetUpgradeSummary` preserves each domain's
counting units, restart hints and authoritative fatal report total; aggregate counters, lazy no-op
headings and App-before-Sys failure precedence remain separate (ADR 0127).
`upgrade --verbose` expands relevant scopes, while `upgrade --verbose --full-plan` displays every planned scope and step. Compact
review groups ordinary changes and code timing by preset. A ready change with an identifiable
preset but an unfamiliar diagnostic keeps its compact step line within that preset
([ADR 0186](../decisions/0186-upgrade-step-diagnostics.md)). In a batch, effects without a unique
recorded owner stay under their domain even when only one preset changes. The upgrade prompt names the
external target when exactly one needs one-time authorization. Successful preset updates share
one result count, while preservation, failures, and follow-up hints stay visible.
Compact review combines known routine App/Shell cache writes into one internal maintenance summary;
verbose review retains their category/file steps. Permissions, code boundaries, preservation,
blockers, and unknown diagnostics remain visible (ADR 0099). Ready cache-only App scopes move
uniquely Core-attributed cache write permissions under maintenance and stale-source notices
under Warnings; ambiguous effects retain their original App review.
`upgrade --pull` pulls and reloads first. Existing dry-run/status remain separate preview/inspection paths.
Scoped external-code trust, ownership, and administrator authorization remain additional gates.
App Plan and Action IR construction share static relocation eligibility. Typed optional step kinds
carry relocation, stale-prune, forced-removal and shared Shell code intent; they enter the fingerprint
and replace diagnostic-string routing without turning Plan steps into executable Actions. App apply
methods share exact approval/IR/permission validation and retain action-specific live-state checks.
Recovery planning dispatches read-only action assessments after receipt-conflict checks; approved
recovery re-plans under the lock and dispatches rollback handlers in reverse action order (ADR 0104).
CLI approval orchestration lives in `cli/src/lifecycle_plan.rs`; its `render.rs` child only projects
reviewed Plans into terminal lines. App upgrade phases share one mutable receipt/report state; Shell
transaction orchestration retains locks and durability boundaries while dispatching resource-specific
preparation and recovery handlers (ADR 0111). These extractions do not change Plan fingerprints.

App ownership preflight now returns captured per-file facts or a typed stop decision before the
generated/static planning phases. Shell convergence visits category cache, shared snapshot and
affected siblings before per-command assessment. The same accumulators retain observation and
step ordering; these facts do not survive into approved execution. App install/removal coordinators
retain the existing preparation effects, per-file receipt commits and finalization order, projecting
typed outcomes into unchanged local reports. Sys journal coordination dispatches through a borrowed
Sys-only action view to resource helpers. CLI `lifecycle_plan/classification.rs` centralizes terminal
grouping over the unchanged Plan, with unknown diagnostics remaining visible (ADR 0115).

App multi-file execution commits each resource's matching receipt before proceeding. A later receipt
failure retains that action's journal for explicit recovery while earlier committed resources remain
committed. Replaying the lifecycle approval cannot resume or recover the interrupted operation;
recovery and the remaining lifecycle work each require their own fresh review. The outer lifecycle
lock is acquired before approval revalidation, so state changed while waiting rejects approval before
preparation can reconcile caches or evaluate generators.

After approval, the CLI upgrade report applies the same relevance rule to unchanged App and Sys
outcomes; `--verbose --full-plan` restores their individual rows (ADR 0098). The structured
lifecycle result still includes every selected item.

Sys bootstrap uses the dedicated `sys-bootstrap` Plan operation rather than a lifecycle install.
Interactive or profile selection resolves to an exact ordered item list before planning. The pure
planner observes command/path presence without executing detection, binds run-manifest,
environment/proxy and profile state, and derives package-provider, script, administrator and
profile permissions. It retains item-local permission resolutions plus separate profile and shared
write scopes before merging the aggregate set. The CLI uses these fingerprint-bound scopes for
bootstrap review; `--verbose` expands identities and diagnostic codes (ADR 0086). Approved execution re-plans before any detection command, installer,
materialization, profile write, or receipt mutation. Its existing domain report remains separate
from `LifecycleResultV1`.

Capability statements are parsed from the same immutable snapshot: one App category table, one
table per Shell command/platform variant, and one table per Sys item. Static validation checks
version, placement, structured paths, payload-free identities, and duplicates without executing
Preset code. Typed metadata describes Core-bounded effects; explicit command, filesystem, network,
and system entries remain unverified author statements. Their absence does not block planning.
Shell/App structured `env` entries derive their source/sensitivity permissions before planning and code analysis; only `preset migrate` converts legacy string entries. Runtime mapping and receipt formats remain unchanged.
Environment input identities and Administrator authorization keep executor semantics, so a missing
required contract remains non-ready. Shell/Sys defaults resolve per target before fingerprinting.

Core classifies triggered App, Shell and Sys executable entries independently of permission fields.
The compatible v2 unrestricted identity is an author statement and cannot alter classification.
The `preset` trust target enumerates current requirements before persisting separate per-target grants.
A missing current-platform Sys manifest contributes no targets. If the manifest is present, its
load errors stop both inspection and enrollment before any grants are written.
Snapshot grants bind the complete effective category files, bytes, executable flags and source layers. An explicit
`--development` grant binds the target/capability and current local source-root/layer
identity while allowing content changes. Schema v1 grants require review again.

## App script execution snapshots

App `generator`, `hooks` and `artifact` modules own their distinct execution contracts. Generator
activation/manual policy gates precede trust and bounded execution; failures redact untrusted stderr.
Hooks stop on a category failure but continue other changed categories, preserving prior notes.
Artifact preview returns before effects, implicit execution captures output and reports non-fatal
failures, and explicit execution inherits I/O and propagates failure. Environment mappings remain
entry-local. These modules share the existing trust gate and `app_script` mechanism, not a generic
runner (ADR 0126).

After trust and Plan approval, App generators, script hooks and artifacts materialize the complete
captured effective category into a fresh owner-only invocation directory below
`shine_dir/runtime/app/<category>/`. Entry paths and cwd use that copy. `SHINE_APP_DIR` and
`SHINE_APP_SOURCE_DIR` identify the effective copy; `SHINE_APP_OVERLAY_DIR` identifies the captured
effective overlay subset. Without a captured overlay, execution explicitly injects an empty
`SHINE_APP_OVERLAY_DIR` so ambient or caller-injected paths cannot select uncaptured files.
Relative imports therefore cannot reopen changed checkout helpers.
Bun dependency mode still comes from the captured script's source layer. Execution and spawn errors
both clean only the invocation tree; persistent artifact output uses the existing state/cache
paths. Plans declare the create/remove effects before execution (ADR 0092).
On Windows, RealHost attaches each suspended snapshot script to a private Job before resuming
it. Generators always close the Job with tree cleanup. Successful script hooks and artifacts
release the limits before closing. File groups reuse the same launch primitive with their
existing completion and cancellation policy.

## Shell availability and ownership inspection

Shell inspection joins the effective platform-selected Preset commands with manifest-only targets.
`shell/inspect.rs` owns the read-only flow: load categories/manifest once, compare each category
snapshot once, observe each command in the existing order, then project changes/status without Host
access. A private target binds captured category/file, matching receipt and category snapshot state;
private observations retain desired delivery and source/launcher evidence for that assessment only.
Full-content inspections retain source and rendered bytes for available commands. Status and
update callers request content only for installed commands. For a receiptless command, they
first probe its launcher so legacy installations still receive content comparisons.
Available rows stay in category/command order; receipt-only rows follow in manifest order. Preserve
snapshot comparison errors as non-current, source read error contexts, status priority and diagnostic
wording. Inspection and snapshot comparison accept only `FileSystemObservationHost`; they acquire no
operation lock or approval and execute no Preset code. See
[ADR 0120](../decisions/0120-read-only-shell-inspection-phases.md).
Receipt-only records are inspection data and never enter execution as reconstructed metadata.
Detailed CLI updates retain that Shell runtime's captured effective Preset for an on-demand,
observation-only category snapshot comparison. Local-only file details include raw added/removed
bytes and Unix executable intent; they never enter serialized frontend reports. Each category
diff prints once per invocation after that category's selected command rows/details and before
the next category, including for a single-command target. Detailed status groups receipt-only
siblings with their category before rendering. Snapshot reads still occur at the first updated
command; only printing the captured category diff is deferred. Link/non-directory and
read failures fail the detailed comparison rather than following links or claiming no change.
Invocation-local diff state retains category observations and borrows command byte pairs to avoid
repeating identical raw/command or shared-script diffs. Rendered changes remain independent of raw
snapshot changes, including env-only updates. No displayed-text truncation or hash determines deduplication.
The planner and inspection share the observation-only launcher probe with category, overlay, and
receipt roots. CLI update separates conflicts/missing Presets from pending updates; detailed views
keep the same status. Upgrade preserves absent-source commands and blocks shared snapshot
replacement when it would affect a retained missing sibling. Explicit uninstall remains
receipt-driven even after an external category disappears (ADR 0081).
Shell upgrade planning also projects source-command receipts in execution order and reuses the
read-only profile-file comparison. Only observed profile differences contribute profile steps and
permissions; the compact review labels them as internal Shell integration (ADR 0096).

The CLI `status/shell.rs` adapter preserves command identity and Core status/attention flags while
projecting existing display fields. List grouping uses typed severity, update outcomes and pending
matching use explicit `shell/<category>/<command>` identities, and diff/uninstall selectors use
`<category>/<command>`. Lifecycle target construction retains the legacy terminal-component
normalization for non-canonical receipt command names. Display labels and symbols never feed those
decisions. Snapshot capture,
read order, category sorting, last-row tie selection and partial-install rules stay unchanged;
this projection does not grant approval or launcher ownership (ADR 0125).

## Frontend Service inventory

The CLI and future adapters construct `FrontendService` from the same captured `CoreRuntime`,
immutable effective Preset snapshot, and host observation ports. Inventory parses App/Shell/Sys
metadata through Core, loads version-gated manifests and receipts, and observes target-launcher
presence without executing Preset code, detection commands, or host mutations. Ownership and
launcher conflicts remain part of later inspection contracts.

```text
captured RuntimeContext + immutable PresetSnapshot + observation host
    → Core metadata + manifest/receipt/launcher evidence
    → canonical available/installed target union
    → InventoryReportV1 + safe diagnostic codes
    → adapter-only grouping, filtering, and rendering
```

The stable report never contains the manifest path, destination, content, argv, environment value,
secret, or local source error. Manifest-only targets receive `frontend_inventory_preset_missing`;
the CLI compatibility adapter still applies its released App/Shell visibility rules. Existing
`RuntimeEvent` values and inspection paths remain private side channels and are not serialized.

Plan review remains separate from approval: future AI adapters may return a review request, while
only trusted human-facing frontends create a one-shot approval after affirmative review. Apply
continues to recapture inputs and validate a regenerated exact Plan.

## Frontend inspection and review

`frontend/inspection.rs` projects Core App/Shell/Sys assessment into `InspectionReportV1` while
returning local-only domain details for CLI rendering. Physical paths, raw errors and diff contents
never enter the report. Opaque resource identities hash normalized logical source names. App
update applicability and update lifecycle outcomes are service-owned. For manual generators,
new files require category installation. A changed destination has no supported file move.
Moving only saved personal JSON choices previews a receipt write through upgrade.
Only evaluated changes at the latest owned destination can suggest refresh.
Sys inspection additionally includes bootstrap receipts as recorded state,
without changing inventory v1's managed-only installed Sys compatibility contract.
CLI verbose status retains the same inspection's managed installed rows, updates and safe states;
current and missing-source records remain visible without another query or live probe.

Default App/Shell/Sys service inspection and `ReadOnlyFrontend` inspection accept only a
`FileSystemObservationHost`. App default inspection uses the existing selected static assessment;
trusted explicit generator evaluation feeds the same report projection through its separate
execution-capable entry. `runtime/sys/inspect.rs` reads managed receipts and compares desired
snapshot inputs without live resource/provider probes. Preset parsing and desired Sys builders
need no Host; manifest version/error rules and read order remain unchanged (ADR 0129).

The CLI's dedicated Sys queries add the managed plan and attached startup check
(ADR 0236). List and update observe the entire batch. Both info routes narrow the
resource reads to one ID while comparing enabled sibling destination declarations.
Removal uses the old receipt even when the new declaration conflicts. Per-item
observation errors leave independent rows visible and block approval of the batch.
Upgrade and refresh retain the complete claims set through
administrator filtering and approval revalidation. Never diff personal startup text.

The generic runtime harness now enters these Frontend inspection paths: App assertions use a
receipt and actual destination, and Shell assertions use declared command availability. Both
check read-only Host operations. The retired generic `inspect_snapshot` path and its DTOs have
no production role. CLI lifecycle tests call dispatch's `*_approved` handlers with an explicit
confirmation choice; removing convenience wrappers does not change approval flow (ADR 0138).
The observation-only App capability test and static/generated partial-failure regression also
enter `FrontendService::inspect_apps`; the old observer-ignoring runtime forwarding method is
removed. Read-only assessment, explicit generator evaluation and report projection remain the
production owners (ADR 0139).

Shell source discovery and description tests follow captured embedded/external snapshots into
`CoreRuntime::shell_categories`; the retired CLI `.sh` scanners are not compatibility owners.
Validation output tests follow `validate_path` into Core's discovery, validation and report
aggregation, then render the returned report. Golden normalization touches only already-asserted
temporary paths, never validity, diagnostics or counts (ADR 0135).

Asset copy tests enter `copy_embedded_preset` and pristine `extract_embedded_prefix`; concurrent
export tests enter `handle_preset_export` and use each Config's prepared overlay inventory.
Both retain the same shared extraction/publication checks. Removal tests instead enter approved
Shell uninstall and Core's receipt-aware lifecycle, never asset-reader deletion. Config file
regressions use `read_minimal_config_file`; global-only initialization uses the production
`load_runtime(LoadMode::Initialize, None)` owner (ADR 0136).

The CLI list facade delegates ordered observations to `list/query.rs`, pure grouping and action
selection to `list/projection.rs`, and output to `list/render.rs`. Global and targeted update share
`generator_review.rs` to present the captured App generator assessments. Local query results retain App
inspections for diff collection without re-evaluation. The command captures the effective
Preset once, including its overlay. Capture identifies the global Git mirror independently of the
selected base and overlay. Migration guidance compares captured origins with mirror ownership,
including aliases of the selected user source. Global updates and qualified App/Shell operands can assess compatibility before trust loading.
Qualified App inspection resolves its category from the snapshot before reading other metadata.
For a bare upgrade, compatibility assessment and lifecycle planning use the same App or Shell
namespace. File and display aliases use the installed target resolver. Its category selects the migration report
from the same snapshot and released baseline before optional generator evaluation. Catalog selection, explicit
generator evaluation, App source labels and detailed Shell diffs consume the same snapshot.
The source note uses the overlay selected for capture, even if the checkout appears or disappears later. Before generator
evaluation the CLI reloads the trust store for the captured Shine directory. Filesystem
observations still run at their respective query and display phases. Mutation preparation takes
a fresh snapshot after review. Simple Shell inventory projects only available/installed targets;
a receipt can establish installation even when its launcher is missing.
Managed Sys inventory uses the frontend's OS/managed receipt filter; its former test-only runtime
query has been removed (ADR 0134). Update derives Shell display rows and lifecycle outcomes from one inspection.
Pending rows retain deployment changes even when Live trust review takes precedence in the status.
For a Live destination, show the recorded changes and direct the user to inspect the affected command.
Withhold category and batch upgrade hints while keeping sibling updates visible. Switching to Snapshot
keeps the category snapshot diff and normal upgrade guidance.
Update queries App, Sys and missing sources before output. Status prints its initial note and Shell
attention before loading App/Sys, then queries missing App sources through the existing read-only
frontend. Installed App inventory reads receipts independently and checks source metadata only for
receipt-owned categories, using the same logical source key as installation. Receipt-only App resources prevent an empty-status result and reuse the retained-content
notice/uninstall preview; they do not enter active App rows or summary counts. Detailed diff
collection remains after the original empty-result checks (and after initial update attention
output). Renderers still perform the existing per-row
diff display reads. Generator evaluation remains opt-in.

`frontend/review.rs` dispatches typed workspace-local `ReviewRequest` values to existing pure
planners and wraps the unchanged `PlanV1`. CLI review and preparation use this service. Neither
request nor report contains approval; opaque input versions remain attached to the reviewed domain
request through execution. See ADR 0078.

## Frontend operation state and safe events

Each domain executor loads and validates its journal once, extracts recorded action progress, and
passes that exact journal and bytes to its existing recovery planner. The service hashes the local
operation identity and emits counts plus the payload-free recovery Plan. An idle report means no
journal was observed; journal presence does not establish that a process is alive. Counts are
durable bookkeeping, not a substitute for receipt/positive-marker and live-resource validation.
Corrupt or future journals return a safe diagnostic without cleanup.

[Runtime recovery checks](../decisions/0225-recovery-evidence.md) use the same domain readers
and planners without loading configuration. Inspect private App evidence before ordinary App
evidence, then Shell and Sys. Report each result independently. While a private journal may be
pending, only decode the ordinary journal. Its recovery assessment needs a fresh read after
private recovery. No Plan or approval leaves this check.

When both App journals are present, `app recover` announces private recovery first even if review
fails. One approval covers one transaction. After private recovery succeeds, the CLI checks only
whether the ordinary journal remains and directs the user to a new review.

App, Shell and Sys execute with the journal and original receipts used for the final locked approval
check. Parsing and fingerprinting use the same manifest bytes. Shell projects receipt changes
on a separate copy. A change to either file at recheck stops recovery before writes.
Private App recovery compares the full observations again. After removing a replacement,
verify the protected rollback identity and vacant destination before moving the file.
Verify the moved identity before any remaining permission repair and the final pair before
clearing the journal. Copy and managed JSON recovery
compare live destinations, backups and rollback material with the final locked Plan before
selecting an action, including both ends of a relocation. Removal recovery checks all
affected paths again after restoring a receipt. JSON recovery checks the pair again
before merging and verifies publication before recording progress. Shell verifies
launchers, rendered files, caches, snapshots and profiles
before restoring receipts. It checks each resource against its reviewed decision at execution.
Recovery diagnostics omit journal and manifest excerpts and duplicate action identifiers.

Each domain records rollback and cleanup in its execution branches. A profile retry can restore
one file and clean up a backup for a previously restored file. The CLI reports both effects
while the serialized V1 report retains its historical counts.

`frontend/events.rs` explicitly projects each `RuntimeEvent` variant to a versioned event kind,
execution-local sequence, optional reviewed canonical target and typed outcome. It never copies
raw codes, details, output, labels, paths or environment values. `ProjectedObserver` forwards the
original event only to trusted local presentation while sending the safe projection to the frontend
sink. Events convey progress, not approval, a durable replay cursor or recovery authority. See
ADR 0079.

## Frontend authority and execution

For an App install request, the read-only facade can explain the proposed operation.
The interactive `shine app install` path can also obtain approval and carry it to execution.

```mermaid
flowchart TD
    request["App install request for a selected target"]
    request -->|Read-only facade| report["Return a safe Plan review report"]
    request -->|Interactive CLI| review["Review the Plan against captured Preset, configuration and target state"]
    review --> ready{"User confirms a ready Plan, including any one-operation code consent?"}
    ready -->|No| stop["Stop before installation"]
    ready -->|Yes| approved["Bind one approval to the reviewed request and Plan"]
    approved --> fresh["Recapture inputs and regenerate the Plan for that request"]
    fresh --> matchPlan{"Configuration revision, Plan fingerprint and permissions match?"}
    matchPlan -->|No| stale["Reject before installation; a new review is required"]
    matchPlan -->|Yes| apply["Core rechecks approval and executes the App install"]
```

For eligible external code, the interactive confirmation can include consent for that exact
code in this operation. A later `shine update --run-generators` evaluation of an external or
overlay generator still requires matching persistent trust.

`FrontendService::capture` accepts distribution-resolved context and source settings and delegates
effective snapshot capture to the shared host-backed bootstrap. Trusted distribution code supplies
an opaque configuration revision. `ReadOnlyFrontend` returns only safe reports and safe diagnostic
errors; it has no execution, generator evaluation, runtime or approval constructor access.

Trusted human review retains the exact request and configuration revision alongside the Plan.
After confirmation, its consumed `ApprovedOperation` carries that request through fresh validation
and the shared execution dispatcher. CLI preparation recaptures configuration and Presets before
execution; all domain adapters call `lifecycle_plan::execute_reviewed` and only render returned local
details. They do not construct legacy approval, match fingerprints or rebuild execution requests.

The service emits safe progress around all dispatched calls and preserves raw observer events for
local renderers. Normal operations reuse `LifecycleResultV1`; specialized operations and recovery
retain distinct identities in `ExecutionReportV1`. Successful call completion does not imply every
item succeeded. Validation rejection produces no execution events or effects. See ADR 0080.

## Preset source compatibility and migration

`shine preset migrate` is routed before mutable config initialization. Default scope uses read-only
discovery for the active external source and overlay. It skips absent configuration files.
A missing explicit base or manual overlay stops planning. The implicit state-local preset directory
and a managed overlay awaiting its first checkout may be absent. An explicit repository,
category, or manifest path still requires discovery to identify the runtime's managed checkout.
[Migration discovery](../../../cli/src/config/discovery.rs) reads user settings without loading
project configuration. Compare resolved edit paths against the reserved checkout even when
the user has selected a manual overlay or unlinked the mirror. Core
plans only `shine.toml` changes from one effective snapshot and returns a content-free report plus
process-local candidate bytes. The CLI facade retains approval and execution order;
`preset_migration/discovery.rs` returns named immutable inputs, `assessment.rs` validates candidates, `render.rs` formats reports/diffs, and `apply.rs`
owns source checks, backup and edits. Source checks run before backup and again before applying
any edit; each file is also checked immediately before its replacement/removal (ADR 0124).
Check source destinations and the physical backup parent before creating a private,
exclusive backup set. A backup alias into the mirror stops application before the first edit.

```text
read-only source discovery or explicit PATH → immutable effective/base/current-embedded snapshots
    → released-1.x fingerprint and structural compatibility assessment
    → metadata edits applied to a copy of the layered snapshot → same-category validation
    → versioned hash/action/diagnostic report + CLI-only unified diffs
    → default-No approval → source hash recheck → complete private backup set
    → per-file hash recheck → atomic replace/remove → final status
```

Only exact old built-in metadata with matching executable identity, safe App schema/hook cleanup,
and overlays that reveal valid lower metadata can become edits. Opaque permissions and Sys v1
dispatchers remain blockers. Managed Git overlays stop at diagnosis. Partial independent edits may
land after the complete backup succeeds, but any remaining blocker or apply failure keeps the final
result non-successful and the retained backup supports manual recovery.

`update` prints this same compatibility assessment while continuing its read-only configuration and
release checks. `upgrade` performs it after an optional pull/reload and before lifecycle planning or
mutation. Neither path applies candidates or creates migration backups.

## Static Preset validation

`validation/source.rs` accepts repository, category or `shine.toml` inputs through an observation-only
Host and captures one immutable external scope using the existing traversal/filtering rules.
`validation.rs` keeps the V1 report and diagnostic aggregation. Permission diagnostics run first,
then all App destination branches, then metadata checks in macOS/Linux/Windows order; the first
platform error ends that category's metadata checks. `permissions`, `destinations` and `sys` own
these separate rules. Sys references resolve only against captured bytes. Authoring, lint and
migration reuse the same scope/report path; the split grants no mutation or process capability
(ADR 0126).

## Preset authoring Plan report

`shine preset plan` is routed before runtime config initialization and background update checks.
Core resolves exactly one category directory or manifest, captures one immutable external snapshot,
and runs static validation against that snapshot. Every explicitly declared Shell source must
exist before packing or planning, including entries inactive in the simulated shell.
Only a valid category proceeds to planning. On failure, the plan exposes diagnostic codes and
available TOML syntax locations. Detailed parser messages belong to local validation.

```text
category path + explicit platform
    → one immutable external Preset snapshot
    → same-snapshot all-platform static validation
    → deterministic empty RuntimeContext + InMemoryHost
    → existing App/Shell/managed-Sys/bootstrap planner
    → authoring report (assumptions + steps + permissions + blockers)
```

App and Shell use a first-install lifecycle request. The authoring context explicitly selects Zsh
for macOS/Linux and PowerShell with synthetic Windows profile paths for Windows; it never inherits
the compiling host's shell. Missing Shell template inputs become a typed, redacted blocked step,
not an authoring construction failure. For a known Sys OS, the simulated platform must match
the category (both Arch and Ubuntu use Linux). Sys then partitions the validated manifest into
managed and init items and emits separate managed-install and bootstrap sections. The synthetic
context contains no env values, secret versions, trust grants, detected commands, manifests,
destinations, or administrator state, so related blockers remain visible. The output deliberately
drops source/state digests and fingerprints: it is not a security Plan approval and cannot enter an
apply path. Planning may perform only in-memory filesystem or split-DNS observation and never
process, network, privilege, or mutation operations.

## Preset lint

`shine preset lint` shares source-scope capture and all-platform validation with `preset validate`.
Only a validation-clean immutable snapshot reaches lint policy. Core loads the already-authoritative
App, Shell, and Sys models for each relevant platform, deduplicates logical findings, and emits a
versioned report with no physical checkout or suspected private path.
Unavailable App models are a normal per-platform omission. Synthetic contexts select PowerShell
on Windows and Zsh on Unix so lint covers the same resources as validation.

```text
repository/category/manifest path → immutable scope → all-platform validation
    → Core metadata models → quality/portability/minimization rules
    → stable logical diagnostics → optional --deny-warnings exit policy in CLI
```

Default lint success means the Preset is valid even when advisory warnings exist. Strict CI is an
explicit frontend exit policy and does not change report contents or runtime acceptance.

## Preset fixture tests

`shine preset test` loads one category and its versioned `shine.test.toml` from the same immutable
snapshot. Each unique named case selects a platform, materializes only declared observations into a
fresh `InMemoryHost` and isolated context, derives requested trust grants from the exact current code
requirements of the selected category (including its OS for Sys), invokes the synthetic authoring
Plan flow, and compares only declared structured expectations. Missing expectation fields are ignored;
explicit lists compare as sorted sets. Opaque secret versions feed `PlanningInputVersions`; their
text and all synthetic contents stay out of the report.
Invalid host observations fail their named case and later cases still run. Terminal
analysis failures retain completed results and identify the unfinished cases.
Fixture parsing exposes no executable or real-host setup path.

```text
category + shine.test.toml → strict fixture schema → platform + bounded host observations
    → fresh InMemoryHost/context + exact derived trust grants → synthetic authoring report
    → structured action/permission/diagnostic expectation comparison
    → stable per-case failure codes + versioned aggregate report
```

## Preset schema reference

`shine preset schema` combines Core-generated JSON Schemas with help rendered from the current Clap
command tree. The CLI adds presentation metadata only; it does not maintain another schema model.

```text
shipped Rust authoring types → schemars draft 2020-12 documents
live Clap preset subcommands → generated long help
    → versioned deterministic reference JSON or compact text index
```

## Preset copy and export

Template creation and built-in copy resolve the runtime directory without loading the
configuration. A reserved output stops both commands before staging (ADR 0194).

The CLI resolves the selected output root, walks each nested parent without accepting links or
Windows reparse points, and rejects linked/special destination entries. It writes and syncs a
same-directory staging file with final permissions, rechecks the path, then uses Core persistence
to replace an entry or publish without replacement. A concurrent non-force winner is skipped.
Forced replacement does not modify another name pointing at the old inode.

## Preset pack

Packing captures the selected category once. The same traversal records file bytes, executable
flags, links and dependency entries for validation and bundle policy. Core validates the source
snapshot. If the category contains a root `shine.test.toml`, Core removes it from the captured
snapshot and validates the remaining files. That validated snapshot supplies the bundle manifest
and tar.gz entries. The CLI resolves the category and output parent through
symlinks and parent components, rejects output inside the category or managed mirror, and performs the requested
atomic output write at the resolved parent. Missing output directories are created only after this
check. Without `--force`, Core persistence publishes the synced temporary file without replacement
(Unix hard-link publication, Windows write-through move without the replacement flag), so concurrent
writers cannot overwrite the winner. Existing entries report `output_exists`, including dangling
symlinks; `--force` retains atomic directory-entry replacement.

```text
category capture → source validation → link and dependency checks
    → remove fixture and revalidate if present → file policy checks → sorted files and shine.bundle.json
    → fixed tar/gzip metadata → bytes + SHA-256 → explicit CLI output
```

## Scoped external-code trust

`core::runtime::trust` derives requirements only from the immutable logical Preset snapshot. Each
requirement binds a canonical App/Shell/Sys target, capability kind, digest of the complete effective
category snapshot and source layers, and the target/capability identity.
`core::trust::evaluate_trust`
matches that requirement against versioned grants without consulting project configuration.

```text
complete effective category snapshot + trust layers + target/capability
    → TrustRequirementV1
    → exact match against global owner-only trust.toml
    → trusted or stable missing/stale decision
    → decision bound into Plan state → separate one-shot Plan approval
```

The CLI loads `~/.shine/trust.toml` before constructing `RuntimeContext`. `shine trust grant`
derives and renders the current requirement, confirms with default No, then atomically stores only
the reviewed identities. Category content or layer changes do not match snapshot grants; source
root/layer changes and managed Git selector changes do not match development grants.
Capture eligible physical roots before and after reading the tree. Keep lexical paths
for deployment and reject local development grants for detached mirrors.
Apply the [implicit-source checks](../decisions/0196-implicit-code-and-managed-overlay-trust.md)
before generating a code requirement, including for one-operation approval. Old v1 grants remain listable
and revocable but are unsupported for execution. Legacy coarse booleans are diagnostic-only.

## Shell install and uninstall

Shell lifecycle targets are either a category (`utils`) or one command in a category
(`utils/shine-env-export`). Embedded sources and external snapshots remain category-scoped shared
deployment material so a command can consume sibling resources, while launchers and
`shell-manifest.toml` receipts are command-scoped.

Approved lifecycle execution takes `shell-lifecycle.lock` before regenerating and validating its
Plan and retains it through receipt persistence and cleanup. Recovery, completion updates and live
rendering use the same lock; any privileged transaction lock is acquired afterward. Standalone
receipt updates also lock, while internal updates reuse the outer guard (ADR 0106).

`shell/lifecycle` carries selected targets through typed preparation and application states, then
produces pure reports. Install preview stops after selection. Install and upgrade require
approval before preparation. Snapshot and rendered replacements use the journaled delivery path. Uninstall without approval only previews removal. Cache
preview and apply select the same receipt-bound, byte-verified Embedded scripts.
Neither enumerates a whole preset directory for deletion. App cleanup preserves
preset trees without a physical ownership record ([ADR 0193](../decisions/0193-uninstall-cache-ownership.md)).
Manifest reconstruction, Action IR validation and recovery conversion share
[receipt validation](../../../core/src/action/shell_receipt.rs). Use the recorded format
to reconstruct an installed launcher. [Delivery selection](../../../core/src/runtime/shell/delivery.rs)
determines the desired format for a reviewed install or upgrade.

Inspection, planning, launcher preparation and manifest construction share pure source layout and
`DesiredShellDelivery` facts. No Host observation is retained across human approval. Delivery is
built at the original Bun-policy assessment point. Native PowerShell and live Bun launcher format
identities both participate in receipt current-ness, so a refreshed native launcher converges on
subsequent upgrade review (ADR 0116).
`launcher.rs` groups borrowed invocation fields and expands every native launcher resource through
one preparation function. `launcher/templates.rs` owns pure platform bytes and quoting; it does not
observe or mutate files. Creation and current-status reconstruction retain their distinct legacy
name/format choices. Format markers, companion ownership and exact mode/byte checks remain unchanged
(ADR 0128).

Transaction preparation retains each journal Action and its execution payload in one ordered
`PreparedShellStep`. Apply projects the Action IR from those records, validates it and its exact
permissions, publishes the journal, then executes the same records with the existing per-action
progress saves. Payload bytes stay in memory; journal and recovery schemas are unchanged (ADR 0117).
Within profile steps, each file record pairs the complete file contract with its private desired
bytes. The journal clones those contracts; apply consumes the paired records without positional
matching to the journal file list (ADR 0155).
Cache removal retains only a prepared phase marker and reads paths and previous identities from
the same step's Action file list, with the existing per-file live rechecks before rename (ADR 0156).
Cache replacement projects its Action file list from paired contract/byte records. Apply consumes
those records, taking paths, previous presence and desired mode from each contract (ADR 0157).

Journal admission, marker eligibility, commit and recovery dispatch share a private borrowed
`ShellAction` view with exhaustive domain conversion. Commit checks all live resources and receipts
before starting ordered rollback cleanup, then removes the journal only after every cleanup succeeds.
Recovery checks overlapping receipt sets against the same original manifest. A rendered
file and its category snapshot can cover different subsets of the same commands. Merge
their reviewed receipt repairs before reversing the resources. A legacy launcher that
acquired a receipt blocks review even when no profile needs updating.
Launcher creation/update still commit from matching receipts without positive markers;
other Shell actions keep their explicit markers. No persisted schema or Plan changes (ADR 0118).

Command install filters metadata before transforms and launcher creation. Only selected
commands receive new delivery details. Category install retains the existing replace-category reconciliation.
For embedded sources, Core derives one payload-free `ReplaceShellCache` action per selected category
that has actual extraction writes. The action includes missing files and differing existing files
during upgrade or under `--replace-managed`; skipped and unrelated files stay outside the action.
Each changed file binds old/new hash and mode plus a canonical same-directory rollback, while the
category action binds selected command receipt transitions and a positive commit marker. Recovery
projects the old receipt boundary before dependent rendered/launcher recovery and then reverses only
exact created or replaced cache files. After commit it keeps desired files and cleans exact rollback.
For external snapshots, a changed category tree derives one payload-free `ReplaceShellSnapshot`
action before rendered and launcher actions. The journal binds sorted old/new tree identities,
deterministic stage/rollback directories, selected command receipts and any inventory digest
transitions on verified siblings. After saving the desired receipts, Core records a positive commit marker
before cleaning the exact old tree. Before that marker, recovery projects the previous receipts
into both planning and execution so dependent launcher actions are assessed at the same old
boundary, then restores the exact old category tree. When restoring a moved tree, planning
and execution use the same reviewed stage inventory. A retry after stage cleanup no longer
requests permission to remove that directory. Modified tree state blocks the whole recovery.
For every selected command whose lifecycle transforms produce missing or changed output, Core also
derives a payload-free `ReplaceShellRenderedFile` action before launcher actions. One file-scoped
action binds its previous/desired hash and mode, canonical same-directory rollback, all consuming
command receipt transitions, and a positive commit marker. Recheck the old file before
moving it to rollback. Publish the staged output exclusively with the desired permissions.
Recovery projects uncommitted rendered receipt transitions back before assessing
launchers, then removes an exact new file or restores the exact previous file. Once marked committed, it keeps the desired file and cleans only exact
rollback. Execution-time live rendering remains outside this lifecycle journal.
See [ADR 0064](../decisions/0064-transactional-external-shell-snapshots.md),
[ADR 0065](../decisions/0065-transactional-shell-rendered-files.md), and
[ADR 0066](../decisions/0066-transactional-embedded-shell-cache.md) for the distinct shared-source
ownership boundaries.
For a command with no receipt and entirely absent launcher resources, Core derives a payload-free
`CreateShellLauncher` action, writes `shell-operation-journal.toml`, creates the Unix symlink,
Unix generated launcher, or Windows shim pair, persists the exact command receipt, and only then
clears the journal. Profile reconciliation starts after that commit. An interruption blocks later
Shell lifecycle Plans until `shine shell recover` reviews current receipt and per-resource state;
recovery removes only unchanged transaction-created resources or preserves an already receipted
launcher. Install or upgrade may also derive `UpdateShellLauncher` when the command's old receipt
and every reconstructed launcher resource remain exact. Core journals both receipts, moves each
changed old resource to its same-directory `.shine.rollback`, writes the replacement, persists the
new receipt, removes only exact rollback material, and clears the journal. Before receipt commit,
explicit recovery restores exact old resources; after commit it preserves the replacement and
cleans only exact rollback material. The Plan observes and grants every platform resource, including
both Windows shim files. Approved uninstall similarly derives `RemoveShellLauncher` only when the
old receipt and every reconstructed resource remain exact. Core journals, moves each launcher to
same-directory rollback, removes the command receipt, records a positive `receipt-committed` marker,
then cleans exact rollback material. Before that marker, recovery restores the old receipt if
needed and moves exact resources back; after it, recovery preserves the completed uninstall and
cleans only exact rollback. Modified or foreign launchers remain preserved and outside this proof.
When uninstall selects the last command receipts consuming a regular managed rendered path, Core
also derives `RemoveShellRenderedFile`: the exact file moves to same-directory rollback before the
receipt set is removed, and a positive marker separates receipt absence from committed deletion.
Before that marker, recovery reconstructs missing receipts and restores only the exact old file;
afterward it preserves absence and cleans exact rollback. Unselected consumers and unrelated
rendered files are preserved. Planning, apply, commit, recovery and live rendering validate
the `rendered/shell` boundary under the selected state directory. App and managed Sys reject
file targets there, at required ancestors and at reserved Shine control files, including aliases.
[Invocation-time Live rendering](../decisions/0205-shared-live-rendering.md) takes the
Shell lifecycle and privileged operation locks in that order. It refuses pending recovery,
checks user inputs again and requires one current receipt with a scoped source and output.
New content is staged with its final mode. A mode-only correction uses guarded in-place access.
After releasing the locks and resolving project values, Live Bun checks that the installation
directory still matches before starting the child. A peer refresh in the same directory is allowed.

Before installation or upgrade, bind the actual rendered consumers to the plan. An
unselected consumer can block replacement. Commands in the same upgrade that share a
rendering use one Shell transaction. Check receipts and Live sources after waiting for
the operation lock, before publishing resources. Raw commands read the original source
even when their receipts record a possible rendering destination.
Shell planning and preparation share the [ownership checks](../decisions/0195-preset-cache-write-ownership.md).
New receipts carry per-file evidence for written helpers or a shared external snapshot
inventory digest. Before a shared replacement, capture affected sibling receipts and
probe legacy launchers using both installed and incoming command names. Resolve
directory aliases before parent components in both the launcher target and the
snapshot root. Bind the launcher and its resolved script path within the snapshot
to approval and recheck both under the lifecycle lock. Keep the original paths for
launcher ownership checks. An incomplete Windows pair can still consume the tree.
Preserve the tree on removal and stop replacement until the conflict is resolved.
Require category review for sibling script changes. Journal digest changes for
verified siblings with unchanged sources. Recovery restores this evidence with the previous
receipt. After a partial category upgrade, inspection and planning compare the current inventory
and source hash to each selected receipt. Report a verified receipt-only update from the
published manifest even when no launcher changed. Unverified copies stay in place.
For a mixed category removal, include verified legacy launchers explicitly selected
for removal. Each remaining consumer prevents cleanup of the shared snapshot.
When the final consumer releases verified embedded cache files or an external
snapshot category, Core derives `RemoveShellCache` or `RemoveShellSnapshot`. Exact files/trees move to rollback before
receipt removal, and a positive marker distinguishes committed absence from an interruption that
must reconstruct old receipts and restore exact material. Shell profile reconciliation uses
`ReconcileShellProfile`; recovery merges only the recorded Shine sentinel transition into the
current profile so unrelated later edits survive. Before dropping the rollback copy,
check both the restored block and exact backup. A completed launcher update still needs
its exact replacement even when the rollback copy has already been cleaned.
Status treats a manifest receipt or a compatible legacy launcher as installed; extracted source
files alone are only cache state. Command uninstall removes only the selected managed launcher,
rendered output, and receipt, rebuilds source-command profile wrappers from the remaining launchers,
and removes shared category material only after the last installed command is gone. Foreign command
entries are never removed.

Every mutating or dry-run Shell lifecycle entry loads `shell-manifest.toml` before extraction,
snapshot, render, launcher, receipt, or profile work. Normalize supported schemas in memory.
Read-only status/update preserves the file. Mutations write v2 unless a
`runtime-bound-v1`, `live-bun-v3` or `windows-bun-utf8-v1` entry requires v3.
Self removal computes the expected empty receipt with the same encoder.
Reject future versions before mutation. The Shell adapter emits one `shell/<category>/<command>` outcome per installed or
selected command. Read-only update maps typed row changes to `pending` plus write-preview effects;
foreign launcher ownership is `conflict`, not pending, and upgrade preserves that launcher and its
receipt. Shared cache/snapshot/rendered effects attach to affected commands without turning source
presence into installation evidence.

Shell execution emits CLI-private presentation events instead of writing terminal output. The
terminal renderer owns shared upgrade-section state, while writer-backed recording tests pin
quiet/verbose sections, conflicts, profile hints, and stdout/stderr routing.

Embedded source/cache replacement preparation lives in `shell/cache.rs`; shared rendered-file
preparation lives in `shell/rendered.rs`. Keep cache overwrite/preserve rules, source/mode selection,
transform inference, shared-output conflict checks, report ordering and lifecycle preparation
side effects unchanged. Both pass named local receipt transitions/removals through
`shell_action_executor/receipt_changes.rs` to the existing V1 Action contracts. The conversion
preserves target, previous/desired receipt, order and optional absence; validation, exact approval,
journal publication, receipt commit and recovery remain with their existing owners (ADR 0130).

## Shell launcher invocation

Reviewed installations and upgrades select [runtime-bound-v1](../decisions/0204-shell-runtime-binding.md)
for ordinary Bun and transformed Native Live. Ordinary Bun with declared inputs runs
`shine --config-dir <root> env run --no-workspace` with the ordered mappings. With no
inputs it runs Bun directly and passes the installation directory to nested Shine commands
via the child's environment. Native Live passes the root to `__shell-render` before executing
or sourcing the rendered script. [Fish functions](../decisions/0230-fish-native-live-source.md)
use `__shell-render --source-command` for transformed Native Live receipts and source
the returned path in the calling session. Native links are sourced directly.
Both Bun routes reject reserved mapping targets before
value resolution, including aliases and Windows case variants.

Windows Bun commands with non-ASCII paths or names use
[`windows-bun-utf8-v1`](../decisions/0231-windows-shell-unicode-paths.md) with the same dispatch rules.
A transformed Live Bun launcher binds its absolute installation root and calls hidden `__shell-launch`
once. CLI loads the user Env layers and captures a check of their inputs.
`prepare_live_bun_launch` uses the shared renderer and returns only the script path,
dependency enum and env specs from that receipt. Core releases both locks and CLI drops the
runtime before loading project execution layers for nonempty mappings. Both this path and ordinary
Bun launchers check for [retired overlay fallback](../decisions/0200-automatic-injection-during-migration.md)
before decrypting inputs. Each route [rechecks the installation directory and script location](../decisions/0206-runtime-directory-and-held-locks.md)
before passing resolved values to Bun. The script may use a different spelling of the
installation root or an independent preset directory. Stdio/cwd are inherited,
workspace discovery is absent, and the hidden route skips version notifications. Empty declarations
still allow template rendering, but never inject the whole Config env table. Later env/spawn errors
leave successful rendered output in place; shared output remains mutable after preparation.
The Windows PowerShell entry explicitly encodes argv for `ProcessStartInfo` with shell execution
disabled, preserving empty args, literal `--`, quotes and trailing backslashes under PowerShell 5.1.
It starts the PATH-resolved Shine executable with inherited stdio/cwd; no additional shell is spawned.

Missing format fields select the frozen legacy launcher. Upgrade, uninstall and recovery
reconstruct resources from the captured format/root, including both Windows shims.
For Snapshot and Live, carry approved launcher resources through the privileged lock wait.
An ordinary install blocks on a required switch if a previous receipt is missing or its
launcher has changed. Upgrades and explicit replacements journal the previous resources.
Verify every selected launcher before publishing the exact set of planned receipts.
A repair with identical old and new receipts needs a separate commit marker. Transfer
the committed sibling inventory digest to the pending launcher check only after the prior
snapshot transaction succeeds. Retain all other approved fields and resources. See
[ADR 0203](../decisions/0203-shell-launcher-compatibility.md).

## App install (`shine app install <category>`)

`CoreRuntime` owns the complete App lifecycle from an immutable preset snapshot: metadata and
destination resolution, one-pass assessment, generators, transforms, Copy/JSON merge, relocation,
ownership, hooks, artifacts, embedded cache, manifest persistence, and Contract v1 mapping. The
CLI supplies resolved config plus `rust-embed` bytes. Shared runtime bootstrap discovers any
external/overlay tree through `PresetTreeHost`, constructs the immutable snapshot, and submits the
request; the CLI renders typed events/reports. There is no frontend-specific directory walker,
prepared-file path, or CLI fallback executor.

App content assessment uses private variants for ready transformed bytes, not evaluated, trust
required and evaluation failed. Inspection projects these into its existing content/error/diagnostic
fields and typed statuses; missing, partial and user-modified installed-file states retain precedence.
Install preserves a last-known-good file after generator failure, while upgrade reports it as failed;
both retain its receipt and keep generator detail in the existing local error channel (ADR 0117).

App, Shell and managed Sys check reviewed write and remove destinations against the
[reserved mirror](../decisions/0194-overlay-reservation-and-clone-staging.md) before
and after acquiring the App lifecycle lock. Plans and recovery use native ownership
checks for derived paths. Host mutations go through `CoreRuntime::io()`, which checks
both sides of moves and the destination of in-place operations. Private App files
repeat the checks around provider locks, publication, receipt writes and cleanup.

Approved App mutations acquire the configuration-scoped lifecycle lock, then replan and
validate the original approval against current state. The guard spans generators, hooks, file
effects, and all manifest saves. Install excludes files marked Preserve before generator assessment
and reports them as user-modified without changing their destination, backup, or receipt. Other
App mutation entry points, including explicit recovery, share this lock (ADR 0105).

The Core flow is:

1. **Metadata** — [Core metadata](../../../core/src/runtime/app_metadata.rs) parses `presets/app/<category>/shine.toml` (category `dest`,
   optional per-`[[files]]` `dest`, `transforms`, `requires_admin`, …). A file destination overrides
   the category root. Core filters by platform before cache extraction, generator execution
   and destination writes. The CLI may already have resolved user Env. An exact platform
   destination takes precedence over the `unix` fallback on macOS and Linux.
   Core resolves `{ base = "data-dir", path = "..." }` against the runtime context's data
   directory. Duplicate effective destinations block installation. Legacy metadata can
   use a `shine-dest:` annotation.
2. **Runtime state gate** — [Install preparation](../../../core/src/runtime/app/lifecycle/install.rs)
   loads the selected runtime's `app-manifest.toml` before cache extraction, generator execution
   or destination writes. [AppManifest](../../../core/src/install/manifest.rs) normalizes versions
   0 and 1 to 2 in memory, accepts 2 and 3 and rejects future versions.
3. **Assessment** — Apply [transforms](../../../core/src/install/transforms/mod.rs) in declaration
   order using user inputs. Exclude preserved personal files and reviewed unchanged privileged
   static copies from the administrator request. A denial stops the entire file loop, including
   ordinary fallback copies. Preparation may already have reconciled caches or run generators.
4. **File operations** — The App lifecycle lock covers both installation paths.
   [Journaled privileged copies](../../../core/src/runtime/action_executor/file_apply.rs)
   retain the privileged operation lock through receipt commit. For a
   [direct privileged copy](../../../core/src/runtime/privileged_files.rs), that lock
   covers file checks, backup, write and any immediate rollback. The file helper releases
   it before the install loop saves the manifest.
5. **Manifest** — Preserve destination, ownership evidence, strategy and `requires_admin` in
   the receipt. The writer emits schema 3 when any JSON merge entry has personal keys and
   schema 2 otherwise. A repeated install can save the same contents again. The
   [read-only convergence guarantee](../decisions/0153-read-only-converged-upgrade.md)
   applies to upgrade.
6. **Result and report** — the App adapter records safe file/receipt canonical targets, logical
   resources, statuses, effects, and diagnostic codes in `shine-core`'s `LifecycleResultV1`.
   App upgrade, hooks, skipped teardown, embedded preset-cache, and purge join the same result.
   Hook failures retain their non-fatal command semantics. CLI-private presentation
   events flow through a writer-backed reporter, and stale cleanup confirmation uses the frontend
   interaction adapter. Reusable results never include absolute destinations, content, raw errors
   or child output, environment values, or secret values.

## App uninstall

Top-level install resolves explicit categories within the named namespace. Explicit `app/` and
`shell/` uninstall targets dispatch directly to their lifecycle handlers. For uninstall, bare names
resolve through Core inventory, including receipt-only targets; ambiguity
requires an explicit namespace. Source availability never substitutes for uninstall ownership.

Ordinary file removal uses the selected runtime's `app-manifest.toml`. Source association
and authorization for teardown are separate checks.

1. Select the latest receipt for each logical source in the requested categories.
2. Remove the installed static Copy using the recorded privilege requirement or remove only the
   receipt-declared top-level keys for JSON merge.
3. For a recorded Copy backup, the [removal Plan](../../../core/src/runtime/planner/app_plan.rs)
   captures current destination and backup state. The receipt records the backup path,
   without an installation-time backup digest. [Journaled removal](../../../core/src/runtime/action_executor/removal_apply.rs)
   rechecks backup type, mode and content hash against the reviewed action.
   [Direct restoration](../../../core/src/install/file_ops.rs) checks that both paths
   are regular files. Preserve conflicts for review.
4. Retire all receipts for the removed logical source. Historical destinations remain untouched.

CLI cleanup also plans removal of the existing App manifest if it will exhaust both ordinary and
secret receipts. Under the App lock, execution checks the remaining receipts and journals after
resource and cache reconciliation. Preserving an external source does not preserve an empty guard.

CLI App and Shell uninstall share a completion policy over typed lifecycle outcomes. Preserved,
conflicting, or failed outcomes produce an incomplete summary and a nonzero actual-command exit,
even when independent resources were removed. Successful preview remains zero. App local file
reports carry the receipt strategy solely for removal/backup/managed-key guidance; stable lifecycle
results and snapshot-bound approval remain unchanged. Shell conflict reporting distinguishes
retained files from receipt cleanup and offers no force override.

## Declarative App action and recovery

`planner/app_actions.rs` remains the approved factory entry. It validates approval before reading
Host state, resolves each static file from the captured snapshot and initial manifest, then evaluates
direct JSON relocation, Copy relocation, JSON merge or Copy branches in that order. JSON
ownership decisions are carried on the reviewed file step. The CLI re-reviews explicit adoptions
before approval. Execution uses the effective managed subset and saves personal exceptions in the
same receipt. Merge, removal and relocation journals distinguish the relevant ownership sets. Pure JSON
subset operations come from `runtime/managed_json.rs`, shared by App hashing adapters, planners and
executors/recovery. Its extraction changes no bytes, hashes, parsing/error order or missing/partial
subset semantics. Host reads/writes, exact approval, journal publication and receipt transitions
remain in the existing domain phases (ADR 0125).
Desired bytes remain local in memory alongside request/Plan/manifest/file references; branches retain
their source/destination/backup/rollback observation order, skip rules and diagnostics. One common wrapper retains Action/operation IDs and file ordering. Ordinary Create/
Update step matching remains target/resource/action based; relocation additionally requires its typed
step kind. Uninstall and appended upgrade stale-prune still use `app_remove_actions.rs`, including
its existing manifest reloads. The factory requires only `FileSystemObservationHost`; construction
locals grant no execution authority. See
[ADR 0121](../decisions/0121-resource-specific-app-action-factories.md).

App install journals new static and generated Copy files at absent paths or unowned regular
files with an available backup path. Upgrade creates them only at an absent, unowned destination
after any approved stale removal commits. Install rechecks the reviewed target after generator
evaluation. Eligible in-place updates use the same rollback and receipt checks in both operations.
Forced reinstall binds changed Copy results to the observed bytes and mode. If a user edited
the file, `RestoreEditedCopy` also identifies the old receipt hash and generation marker.
JSON uses the existing managed-key rollback. Recovery never reruns a generator.
A [same-path switch](../decisions/0239-app-strategy-recovery.md) between Copy and JSON uses
whole-file creation or replacement with both receipt identities. An intervening edit blocks
rollback, including a change outside the JSON subset.
Ordinary uninstall also routes an unchanged, receipt-owned, unprivileged
static Copy through the executor, including restoration of an unchanged canonical persistent
backup. Forced uninstall of a user-modified file uses a separate action for the same static Copy
boundary. Administrator static Copy create, update, and removal reuse these actions with privileged
path mutations under the administrator lock. JSON merge install, in-place update, ordinary remove,
and forced remove use key-owned actions that preserve unrelated current values. App upgrade stale
pruning reuses the same removal actions for unchanged receipt-owned state. A missing destination
permits receipt-only cleanup when the receipt has no backup. Backup restoration checks both paths
before mutation, and user-modified stale state remains preserved. Static
Copy relocation uses one action for the old receipt/path/backup, new absent destination, and new
receipt. JSON relocation uses a separate action for the old receipt/object/rollback, absent new
destination, separate old/new managed-key sets, and replacement receipt. Generators retain their
existing executor and explicit opaque classification:

```text
approved PlanV1
  → include App journal write/remove infrastructure permissions
  → regenerate and validate the exact Plan after approval
  → ActionIrV1(CreateManagedFile; destination + desired hash, no bytes)
    or CreateManagedFileWithBackup; destination + backup + original/desired hashes, no bytes
    or UpdateManagedFile; destination + rollback + previous receipt/mode + before/after hashes,
       no bytes
    or RelocateManagedFile; old destination + optional backup + rollback + absent new destination +
       old/new receipt identities and hashes, no bytes
    or RelocateManagedJson; old destination + rollback + absent new destination + separate
       old/new key/subset/receipt identities, no JSON values
    or RemoveManagedFile; destination + rollback + previous receipt/mode/hash, no bytes
    or RemoveManagedFileWithBackup; destination + persistent backup + rollback + both
       modes/hashes + previous receipt fields, no bytes
    or ForceRemoveManagedFile; destination + optional persistent backup + rollback + distinct
       receipt/current hashes + current/backup modes, no bytes
    or MergeManagedJson; destination + rollback + managed keys + whole-file before identity +
       previous/desired managed-subset hashes, no JSON values
    or RemoveManagedJson; destination + rollback + managed keys + whole-file before identity +
       distinct receipt/current managed-subset hashes, no JSON values
  → every static Copy action binds requires_admin; derive Administrator permission when true
  → validate action permissions are included in the approval
  → acquire host cross-process operation lock
  → for requires_admin static Copy, keep the administrator lock across every check/mutation/commit
    and use privileged write/move/remove/mode operations for destination, persistent backup, and
    rollback paths
  → refuse an existing app-operation-journal.toml
  → atomically persist prepared journal with original PlanApprovalV1
  → atomically create the absent destination, rename original to persistent backup then create,
    rename previous managed bytes to `.shine.rollback` then replace and restore their mode,
    or rename an ordinary/forced uninstall destination to `.shine.rollback`, then optionally move
       `.shine.bak` to destination; JSON actions rename an existing whole object to rollback but
       write only a managed-key merge/removal result
  → atomically persist applied action state
  → App lifecycle atomically persists the matching manifest receipt state
    (owned receipt for create/update; safe receipt absence for remove)
  → removal durably records `receipt-committed` in the journal after manifest save
  → commit re-reads and matches that receipt state
  → update/removal commit removes unchanged transaction rollback material, then removes the journal
```

If execution is interrupted, recovery is separate from ordinary lifecycle planning:

```text
read versioned journal + App manifest + private receipt claims
  → reject private target and rollback overlaps, including aliases through parent directories
  → observe destination + optional persistent/transaction backup
  → build app-recovery Plan bound to exact journal, manifest, and current path bytes
  → matching durable creation receipt => preserve manifest-owned destination/backup; clean journal
  → matching durable update or JSON merge receipt => preserve the current destination and
    remove only unchanged rollback material
  → absent-create: remove only unchanged desired bytes
  → backup-create: restore only original/missing, missing/original, or desired/original safe state
  → managed-update: use the same safe states with `.shine.rollback` and the previous receipt
  → managed-remove: exact old receipt restores unchanged rollback; receipt-committed plus safe
    receipt absence removes it; bare receipt absence restores the old receipt and file
  → backup-restoring managed-remove: before receipt commit, restore only exact
    managed/original/missing, missing/original/managed, or original/missing/managed path states;
    after commit keep the exact user destination and remove only unchanged managed rollback
  → forced managed-remove: before receipt commit, restore the exact user-modified rollback to the
    destination and reverse an optional backup restoration; after commit keep the completed
    uninstall state and remove only exact user-modified rollback material
  → JSON merge/remove: exact rollback supplies prior managed-key values, but recovery changes only
    those declared keys in current JSON and preserves unrelated values; absent-path creation removes
    the file only when no unrelated keys exist
  → existing JSON destinations (including the old side of relocation): before deleting the exact
    rollback file, persist the restored subset hash and preserved mode in the journal. After an
    interruption, review the remaining cleanup against that evidence and the current receipts
  → committed JSON removal: preserve the now user-owned current object, even if a formerly managed
    key was reintroduced, and remove only exact rollback material
  → privileged removal recovery: request Administrator only when the selected safe state mutates a
    protected path; authorize after recovery Plan approval, then use privileged move/remove
  → privileged create/update recovery follows the same rule for protected destination,
    persistent-backup, and rollback mutations
  → changes that conflict with the action's recovery conditions => blocked/preserved
  → `shine app recover` renders explicit destination + operation-journal steps
  → default-No approval, or `--yes` for non-interactive recovery
  → acquire operation lock
  → regenerate and revalidate the same recovery Plan
  → remove or restore only unchanged transaction-created/rollback bytes
  → remove journal
```

The journal contains Action IR identities, paths, hashes, modes, state and the original approval,
never managed/original content or secret plaintext. See
[ADR 0048](../decisions/0048-separate-action-ir-and-explicit-recovery.md),
[ADR 0050](../decisions/0050-backup-aware-app-creation-recovery.md),
[ADR 0051](../decisions/0051-transactional-app-managed-file-update.md),
[ADR 0052](../decisions/0052-transactional-app-managed-file-remove.md),
[ADR 0053](../decisions/0053-transactional-app-backup-restoring-remove.md),
[ADR 0054](../decisions/0054-transactional-forced-app-managed-file-remove.md),
[ADR 0055](../decisions/0055-privileged-app-removal-reuses-typed-transaction.md), and
[ADR 0056](../decisions/0056-privileged-app-create-update-reuse-typed-transactions.md), and
[ADR 0057](../decisions/0057-key-owned-json-merge-transactions.md),
[ADR 0063](../decisions/0063-transactional-app-json-relocation.md), plus
[ADR 0062](../decisions/0062-transactional-app-static-copy-relocation.md), plus
`docs/declarative-action-recovery-prd.md` before extending it to opaque actions.

Ordinary App install/upgrade/uninstall/refresh/artifact mutation never recovers implicitly. When
their planner observes the journal, the blocked Plan directs the user to `shine app recover`.
Read-only status/update inspection does not remove the journal. Missing or invalid journals,
unsupported schemas, opaque actions, and post-interruption user changes fail without mutation; the
CLI reports only a safe rollback count and journal-cleanup outcome.

## App update (`shine update`)

Global update validates the captured App catalog, then limits content inspection and generator
evaluation to categories in the installed inventory (ordinary and private secret receipts).
Installed alias resolution uses that same inventory. Explicit `app info` and the available-target
fallback of `info` can still inspect uninstalled categories. Missing sources are queried separately.
A missing installed static destination remains visible even with an unchanged source.
Distinguish blockers for category installation from the ability to restore a missing file
by upgrading. A missing generator trigger can make reinstallation replace an existing output.
The CLI derives `AppRow` values from the same `AppFileInspection` records that Core
projects into `LifecycleOutcomeV1`. Ordinary inspection never runs generators; explicit evaluation
assesses each file once without a second run solely to build the structured result. No independent
CLI test-only assessment remains (ADR 0127). Manifest-owned current files are `unchanged`; source,
new-file, relocation, or missing-destination work is `pending`; user-modified destinations are `conflict` with a safe code
and preservation effect. Preview effects describe resource/receipt work without copying the
assessment's absolute paths or content into the reusable result.

## App upgrade (`shine upgrade`)

Core App upgrade re-applies presets (including re-running transforms
with the *current* `[env]` values) through `app/upgrade.rs`. Its private completion enum distinguishes
unjournaled work, journaled updates and journaled relocations. Only the last owns old-source cleanup;
other relocated paths retain the existing uninstall/rollback behavior. Journaled variants retain the
execution capability through immediate manifest save and transaction commit, then release it at the
same per-file boundary. Receipt-save failure leaves the journal for explicit recovery (ADR 0128).
The operation visits every manifest-tracked install and preserves missing sources by default.
Only `--prune-stale` requests removal of unchanged managed entries.
For new automatic files, a missing trigger binds the transformed static fallback.
An installed fallback can skip evaluation only if its managed content, receipt and
transformed source still match at the same destination and privilege level.
For an unchanged receipt hash, persist the first generation marker before repairing an absent
file, replenishing missing keys or replacing an approved user edit. Recheck an existing object
before merging. A fallback that restores the same keys and values retains prior generation
history for that target. A receipt-only change
counts toward the interruption report without requesting a reload or restart.
Without the trigger, preserve prior generated output. Inspection and planning both compare
the static fallback on first review of newly personal keys from a static source. A declined
key can still update the old JSON receipt alone. Recheck the original review before planning adoption.
Skip post-upgrade hooks for categories with failed files, even after a sibling commits.
Verify JSON output before pruning. Observe stale Copy bytes only for their owner's removal.
Generated creations and eligible in-place updates reuse Copy and unprivileged JSON
transactions. Report durable writes even if cleanup fails, including private receipts
committed before ordinary assessment. For a missing Secret with an identical receipt,
the durable applied observation completes the write. Neither rewrite the private store
nor report a private receipt write. Pruning an already absent Secret removes only the receipt.
Pass committed categories to the current file phase. Reinstall also publishes each file
receipt before proceeding, including direct generator fallbacks.
Ordinary removals count as committed only after the journal marker is durable.
When all old sources retire, install independent additions before pruning. A claimed
destination waits for its owner's removal. If no installation record survives an
interruption, the user must review a fresh install after recovery.
`shine upgrade app/<category>` selects manifest entries before the
stale/update loop, so no other app category can be mutated. Shell and managed-sys targeted upgrades
apply the same pre-mutation filtering at their own category/item boundaries. The owning subsystems reapply templates during `shine upgrade` so installed files
pick up changed environment values.

Manifest identity for app files is the preset `source`, while ownership checks remain destination-
based. If metadata changes a source's effective destination, upgrade journals one receipt
replacement spanning both paths. Static Copy binds the old destination/backup/rollback and absent
new destination; interruption before the new receipt restores exact old state. JSON merge instead
binds separate old/new managed-key sets and restores/removes only those keys, preserving unrelated
current values at both objects. A modified owned resource or occupied new destination blocks
relocation without creating a duplicate manifest entry.

Untargeted update checks each enabled managed setting against the effective preset,
receipt and actual resource through observation-only planning. Missing resources,
user modifications, ambiguous ownership and failed queries have distinct outcomes.
Ordinary inventory does not query DNS. Explicit refresh and upgrade filter actual
administrator work before review when requested. First activation requires
`sys enable <ITEM>`. Disable can use a saved record when the source disappears.
Profile comparisons include generated files and only the managed startup blocks.

Windows NRPT lookup uses the item's marker. A domain migration updates the existing rule by its
Windows rule ID. Apply and recovery treat the namespace and ordered servers as mutable rule
content. A failed query aborts the operation and preserves its receipt. A successful query
projects one exactly matching rule into the request's expected content;
owned but mismatched rules return the ownership marker alone. Receipt ownership probes must supply
the receipt-derived content too, rather than an empty payload that would erase the marker on an
exact match. Current resources have no required operation permissions and remain converged.

Managed apply/upgrade/uninstall loads the independently versioned `sys-manifest.toml` before
resource, elevation, or composed-profile mutation. Read-only update uses the same typed receipt
comparison to produce both the existing field-difference rows and `pending` `sys/<item>` outcomes.
Built-in drivers return typed resource/backup effects and typed user-modification conflicts; the
adapter never classifies reusable results by parsing `detail` or raw errors. No-op upgrade does not
rewrite the receipt merely to refresh metadata. Bootstrap execution, profile enable/disable, and
composed-profile sync remain outside the structured managed-resource result. Explicit profile
mutation has its own `sys-profile-enable` or `sys-profile-disable` security Plan: it binds live
detection for enable, the run manifest, desired enabled set, generated profile files, and shell
configuration state before writing either the profile or receipt. A recorded bootstrap item can be
disabled after its integration is removed from the preset. Composition requires definitions for
all other enabled integrations. Profile writers revalidate the approved
plan under the account's Sys profile lock. Each OS records its owning configuration alongside the
phase files. App and managed Sys file operations reserve those records even before creation.
Explicit refresh can establish an owner. A different runtime must first detach.
Untargeted upgrade requires live attachment again under approval. Self-uninstall
defers startup edits to the final review and checks known programs independently of Sys ownership
([ADR 0184](../decisions/0184-account-startup-cleanup.md)).

Managed Sys presentation also flows through the CLI reporter. Item ownership is rendered before
the interaction adapter requests administrator authorization, preserving prompt context without
making terminal or privilege APIs part of the reusable lifecycle result. The renderer retains the
managed action and dry-run mode: preview headings include `(dry-run)`, planned changes use
`→ would update/remove`, and executed removal uses `✓ removed`. Core status enums, receipt
serialization, and lifecycle results retain their existing contracts.

`shine update --diff` expands stale shell/app rows, while `shine update <TARGET>` resolves one
installed shell/app through the same aliases as `shine info` and prints only its stale files. Each
row carries structured pending changes: content, source/destination relocation, a new file,
deployment metadata, or command-entry refresh. Only content changes invoke `info`'s effective-
content renderer; structural changes are rendered field by field. Inline diffs require valid UTF-8
without NUL bytes and are capped at 256 KiB per side. Embedded versus external preset selection,
transforms, and manual-generator behavior stay identical to `shine info --diff` and the upgrade
operation. Target mode returns after the config check and does not perform the binary release check;
managed sys resources keep their structured receipt differences instead.

CLI text diffs use `output::unified_text_diff` for LF-only tokenization, safely encoded headers,
complete hunks and explicit missing-final-LF markers. Info/update alone prepare uniform CRLF display
copies and annotate each side's style, including EOL-only changes; mixed LF/CRLF stays byte-visible.
Migration retains its own candidate-preserving display preparation. Local and SSH broker diffs
still compare canonical TOML without display normalization, then use their existing stdout or
local-TTY encoder. No display rule changes Core status, raw hashes or approval/recheck ordering.

## Generated app files

An app `[[files]]` entry may declare
`generator = { script, runtime, env, when_env, auto }`. The static `source` remains a
safe fallback and stable manifest identity. When `when_env` exists in the active `[env]` table, an
approved install, upgrade, or explicit refresh may run the generator and use its UTF-8 stdout as
the effective source before normal transforms and install strategies. Ordinary read-oriented
inspection never runs it; explicit evaluation may execute it. `app/assessment.rs` owns named execution
policies, while `app/inspect.rs` separates filesystem observations from pure status/change
projection. Default inspection requires only `FileSystemObservationHost`; explicit evaluation
retains the process/trust gates and performs the same one-pass assessment before reading installed
content. Install preview uses the transformed static fallback without executing code (ADR 0124).
Inspection regressions use this production path through `FrontendService`, including copy/JSON
ownership, missing/new/relocated files, manual-generator snapshots and lifecycle projection. The CLI
keeps presentation tests and its real-host refresh integration; removed test-only status helpers
cannot serve as the behavior baseline (ADR 0127).
Explicit refresh delegates to `app/refresh.rs`; `app/refresh_selection.rs` shares generated-file
selection and exact receipt admission with the planner. Each caller loads its own current manifest
at the original observation boundary; no review-time selection crosses into approved execution.
Preparation selects exact receipt-owned generated files and completes administrator authorization; per-file apply retains generator/transform/read/
install/upsert order and continues after a file failure. Completion saves remaining receipt changes
together, then runs post-upgrade hooks for file writes. The approved caller retains the lifecycle lock
and fresh approval gate throughout. A final receipt-save error still prevents hooks and leaves the
already-applied file writes with the previous durable receipt; no new transaction or automatic
rollback is introduced (ADR 0130).

The execution and reporting rules remain:

1. The `shine app install` Plan binds the generator's `when_env` gate to approval.
   When the primary key is absent, install and explicit refresh can select the alternate
   `generator.fallback` by its own gate. A failed primary execution never selects the alternate.
   With no enabled generator, install plans the static source without generator execution
   steps or inputs. Only the selected generator needs secret input identities.
   The CLI verifies the captured environment layers before applying an approved install.
   Install materializes enabled generators before applying files, using the normal manifest hash
   and atomic file installer for the resulting content.
2. `auto` defaults to true; automatic generators may materialize during an approved
   `shine upgrade`. Ordinary status/update reports `app_generator_not_evaluated` when dynamic
   output cannot be known without execution. `info`/`update --run-generators` executes selected
   generators once, applies transforms in memory, and computes status/diffs without writing.
3. `auto = false` makes implicit status local-only and excludes the file from upgrade, but explicit
   `--run-generators` evaluation includes it.
   Core projects manual guidance from the same observations as the inspection report. It checks
   refresh strategy before new JSON exceptions are proposed, retaining only saved exceptions.
   A missing trigger on an installed file can make a category install overwrite it with static
   content. Core withholds that advice before the CLI filters by source. The CLI renders the
   reason and keeps independent upgrade and source-scoped refresh actions visible.
   `shine app refresh <category> [source]` explicitly refreshes only
   manifest-owned generated files, with an optional `--force` for user changes. Refresh reviews an
   `app-refresh` Plan that binds manifest ownership, live destination state, generator inputs, and
   potential post-upgrade hooks. Embedded generator Plans also bind the runtime-script
   materialization path before generator execution. The CLI passes that exact reviewed request,
   including opaque secret input versions, through preparation and Core's final pre-mutation Plan
   regeneration. When the target already matches, record first generation at the batch save.
   When the same managed hash requires a repair, save only its marker against the last durable
   manifest, then recheck the full target before writing. Only file writes trigger reloads or restart hints.
4. An existing managed destination is the last-known-good snapshot when a
   generator fails. Invalid JSON output for an installed in-place file fails that file and
   prevents the category reload. A first-time enabled generator failure is fatal.
5. Only `generator.env` values are injected. External preset or overlay generator code requires a
   matching `app/<category>` scoped trust grant. Execution is deadline- and
   output-size-limited. Failed generators may emit one exact allowlisted diagnostic token; Core
   maps recognized tokens and validated HTTP status numbers to fixed safe descriptions and discards
   all other stderr, so URLs, response bodies, credentials, and arbitrary process output cannot
   enter the error report.
6. A Bun generator is resolved against the physical category that supplied its effective script.
   Embedded temporary scripts use `--no-install`; an external/overlay script uses
   `--install=fallback` only with a valid `package.json` + `bun.lock` pair in that category.
7. External evaluation still requires snapshot-scoped trust. Per-file evaluation failures continue
   through the remaining selection and cause a nonzero command result after all statuses render.

The Surge generator downloads the Base64 URI list selected by each file: `SURGE_SUBSCRIPTION_URL`
for `subscription-proxies.conf`, or `W_GET_CLOUD_SURGE_SUBSCRIPTION_URL` mapped into the script as
`SURGE_SUBSCRIPTION_URL` for `wget-cloud-proxies.conf`. It converts supported SS/VMess/Trojan nodes
and writes bare policy declarations. Both files declare `auto = false`
so it runs on install (including `--replace-managed`) or explicit refresh, not ordinary
status/upgrade passes. Its `Subscription` group
loads that file through `policy-path`; other groups reuse the nodes through
`include-other-group=Subscription`. VLESS and unsupported transports are
counted and skipped without logging credentials.

## App artifact build (`shine app artifact apply <app-id>`)

Artifact execution is fully separate from install/upgrade — it never runs automatically; see
[ADR 0009](../decisions/0009-app-artifact-build-explicit-command.md). The CLI reviews a specialized
`app-artifact-apply` Plan, then Core re-plans and validates approval before the following executor
flow for an app preset's `[artifact].script`:

1. Resolves the category from the immutable Preset snapshot and materializes the embedded category
   cache only after approval when embedded mode is active.
2. Resolves the script's location: an overlay's `app/<name>/<script>` wins when that exact script
   exists; otherwise the source (built-in or external) script is used. This lets an overlay keep
   local policy files while inheriting a generic built-in artifact.
3. Creates (idempotently, before spawning) `SHINE_STATE_DIR` (`<shine_dir>/state/app/<name>`)
   and `SHINE_CACHE_DIR` (the OS cache dir via
   the `directories` crate — `<os-cache>/shine/app/<name>`, the same crate/pattern
   `env/workspace/cache.rs::cache_path` already uses for its own per-project cache).
4. Injects only `[artifact].env` mappings whose sources are listed by the category's
   `[permissions].environment`, using the current stored values without decryption, plus fixed
   `SHINE_APP_*` contract variables. The fixed variables win on collisions. Planning fingerprints
   plain values by hash and requires opaque versions for secret-classified names; neither enters
   Plan serialization.
5. Runs the script with `current_dir` set to the resolved app directory and inherited stdio (not
   captured like `post_upgrade` hooks), so build output streams live; a nonzero exit becomes a
   real `Result::Err` instead of being swallowed.
6. For Bun artifacts and teardown, the final script source selects the dependency policy: embedded
   or unlocked external code uses `--no-install`; a locked external/overlay category uses
   `--install=fallback`. Resolution does not alter the cwd, environment contract or permission gate.

For Surge specifically, `shine app install surge` copies the local files and
the generated-subscription fallback into the Surge Profiles dir. The built-in
Bun `build.ts` atomically appends `local-proxies.conf`,
`local-proxy-groups.conf`, and `local-rules.conf` to the corresponding section
includes after `SURGE_PROFILE` is configured. It preserves permissions and line
endings, rejects symlink profiles, and fails when an expected section has no
patchable include. Subscription nodes are not added to `[Proxy]`;
`local-proxy-groups.conf` loads the generated bare policy file through
`policy-path`.

Surge also installs an inert `shine-general.sgmodule` at a fixed per-file native Profiles
destination. Apply prepares includes, validates the installed module against its reviewed source
and native discovery, writes includes, then enables only `shine-general`, verifies state and
reloads. General properties remain untouched in the original Profile. Remove disables/reloads
the module before include cleanup and Core's managed-file removal. Native errors propagate;
retries reconcile current state without introducing property receipts. See
[ADR 0166](../decisions/0166-surge-native-general-module.md).

**Teardown (`shine app artifact remove <app-id>`, ADR 0012).** An `[artifact].teardown` script reverses
`build`, sharing the *identical* resolution and env contract above (steps 1–4). Explicit removal
reviews an `app-artifact-remove` Plan and propagates failure. Uninstall cannot associate logical receipts
with a script. It preserves the artifact in the Plan, warns and skips implicit teardown while
continuing independent file removal. Surge ships a symmetric built-in Bun
`unbuild.ts`; other app
presets may still keep artifact-specific reversal logic in an overlay.

**Lifecycle hooks (`CoreRuntime::run_app_hooks`).** `post_install` (fired by `install`, including
`--replace-managed`) and `post_upgrade` (fired by upgrade or explicit generator refresh) run once
per changed category, require target-scoped trust for external code, and remain non-fatal.
Install and upgrade skip a category's hooks on file failure, including a failed generator
that left its old output in place. A command
hook runs direct argv with its declared env allowlist. A script hook resolves native/Bun code from
the immutable snapshot, is planned and materialized inside the parent lifecycle operation, and
receives its declared env plus the fixed `SHINE_APP_*` contract. It never creates or inherits a
separate artifact approval.

## Shell install / uninstall

The Shell source/deployment model, canonical target parser, external mode, and versioned manifest
are Core-owned. The CLI deployment module consumes those types while retaining the current
distribution adapter for embedded `rust-embed` assets and terminal presentation.

Embedded install transactionally patches selected category assets into the managed cache and
links executables into `~/.shine/bin/`. Core profile reconciliation places PATH setup, source-command
wrappers and supported completion registration in a managed profile; the shell config contains a
sentinel-guarded source entry. Uninstall removes only Shine-managed symlinks/files and deletes the
sentinel block precisely. CLI `shells/profile.rs` retains path and activation-hint adapters only.

Profile mutation tests exercise approved install/uninstall and the production completion entry.
Completion acquires the Shell lifecycle lock, derives source commands from installed receipts and
existing launchers, and calls runtime-scoped profile helpers. The legacy sentinel regression checks
exact update status, preservation of surrounding text and unchanged receipt bytes. These tests no
longer depend on CLI append/remove wrappers (ADR 0139).

For external presets, `external_shell_mode = "snapshot"` first materializes the effective
base/overlay category under `<shine_dir>/installed/shell/`; update compares that snapshot with the
active source and upgrade refreshes it. Explicit `live` mode points raw commands at the external
category. Materialization skips every `node_modules/` directory but preserves `package.json` and
`bun.lock`.

Snapshot deployment accepts snapshot or development trust; live deployment accepts development
trust only. Existing live launchers are preserved after upgrade, while inspection reports targets
that need development-trust review. A category snapshot replacement includes every installed
consumer in the Plan. Even when only a helper changes, selected commands retain the selected
role while other consumers appear as affected by shared code. Check matching trust or explicit
one-time human approval for each before mutation. Uninstalled siblings gain no launchers or grants.

Every Bun launcher includes an explicit package policy. Embedded commands and unlocked external
commands use `--no-install`. When the physical category owning an effective external/overlay script
contains both lock files, the launcher uses `--install=fallback`; the Shell manifest records this
mode and a combined content hash. Snapshot changes are applied by upgrade. Live execution reads the
current package files immediately, while status reports that its receipt and launcher need refresh.
A transformed live launcher calls the manifest-constrained internal renderer on each
invocation, then executes or sources the atomically refreshed file under `rendered/`.

## Managed Sys apply and recovery

Before migration, capture the affected paths and journal identities, run fresh
`RecoveryChecks::inspect` and verify the evidence. Report each domain. Block incomplete
or conflicting evidence and all external edits with pending operations. Independent verified
journals can survive a runtime-only change. Recovery requires a separate reviewed command.
Revalidate the migration inputs before publishing startup changes and commit schema 3 last.

Approved managed operations, bootstrap, independent initialization, profile changes, and recovery acquire `sys-lifecycle.lock`
before fresh approval validation, retaining it through shared manifest persistence and cleanup.
Managed execution, profile switches, initialization, bootstrap and Sys recovery take the App lifecycle lock before the Sys lock. Each domain checks the other's
file receipts and outstanding transaction paths before acting on the same directory entry.
Sys prepares all applicable phase writes and removals before publication. The one-time
migration checks historical bases and preserves possible customizations. Ordinary refresh
compares active scripts directly. Only DNS can produce new managed resource writes.
Legacy file declarations supply diagnostic IDs only. Removal and composition of applicable
enabled integrations require a unique OS and item ID across software and managed settings.
Disable follows the saved intent even if the ID now declares a retired driver. File removal matches recovery ownership
checks for the destination, rollback path and any **recorded** backup (ADR 0237).
The privileged transaction lock is acquired afterward. A manifest
change while waiting invalidates an approval that observes it (ADR 0106).

`sys/lifecycle` selects current preset items or a distinct receipt-only removal, then performs input
and administrator preflight, resource execution, and outcome persistence. Batch items retain their
original order. A later failure leaves earlier committed resources intact (ADR 0116).
Legacy file status, preview and removal use the same uninstall Plan. A pending Sys journal,
linked file or occupied rollback path blocks removal. Capture the regular target and backup
hashes and modes while regenerating the Plan under the lifecycle lock. Recheck the batch after
administrator consent and validate the reviewed identities under the transaction lock before
journaling.

Preserved Sys resources report a conflict without requesting administrator access.
When a managed file is absent and has no recorded backup, the reviewed
`SysMissingFileReceiptRemoval` step permits only removal of the receipt. Under the
privileged transaction lock, recheck the manifest, pending journal and absence of
both the target and rollback file. Even a matching file that reappears needs fresh review. Removed drivers cannot change the recorded privilege.

Legacy file removal and split-DNS changes first derive typed actions and an exact previous
and desired `SysRunEntry`. Core writes `sys-operation-journal.toml` before the first resource
mutation, persists the desired receipt, records receipt commit, and then removes exact rollback
material and the journal. Recovery can still read old create, update, relocate and remove actions.
Split DNS binds the previous and desired typed state. On Ubuntu a file change precedes
the restart of `systemd-resolved`. Failure at that point leaves the journal for review.
An uncommitted recovery that finds the previous file state already in place reports
that active DNS rules need manual verification. It neither restarts the service nor
requests administrator access solely to repeat that step.

A pending journal blocks later mutating Sys Plans. `shine sys recover` captures the journal,
manifest, resource, and rollback observations in a fresh `sys-recovery` Plan. Validate the
previous, desired and matching current receipt versions independently of the container.
Reject duplicate records for the affected item before replacing its receipt. Under the lifecycle
locks it validates approval before and after acquiring the privileged lock, using the freshly
read journal for recovery. Before receipt commit it restores only fingerprint-matching previous
state. After commit it keeps the desired resource and cleans exact rollback. The reviewed
managed-file moves and removals determine both the permissions and execution. Recheck
the paths and split-DNS observations after restoring a receipt. Require an absent
destination before each move. DNS recovery checks the approved transition, verifies
both files after restoring the old resolver and confirms the final layout before
clearing the journal. Committed file cleanup identifies the rollback copy in
the approval step.
Profile recovery compares per-file decisions and identities, including files already
restored during an earlier attempt ([ADR 0229](../decisions/0229-reviewed-recovery-operations.md)).
Disabling an item without a bootstrap receipt completes without profile writes. Profile
previews use the approval planner, including detection, ownership and recovery diagnostics. Explicit
`sys enable/disable` also journals its shell rc changes, but owns only per-phase Shine
sentinel blocks; recovery preserves unrelated current file content. Profile repair/shell switching
can retain the exact previous receipt, including within the same captured second. Only that typed
operation admits an unchanged non-managed receipt; the durable commit marker still distinguishes
rollback from cleanup. Committed cleanup permits already-removed rollback files, while changed
owned blocks, remaining rollback material, or receipts block recovery (ADR 0168).
During explicit profile rollback, Core persists the previous receipt, records rollback intent,
restores every startup file, and records completion before discarding any exact backup (ADR 0178).
After journal removal, the local Sys report sets `review_profile_scripts` for an uncommitted
profile action, including a retry that only finished cleanup. The CLI suggests a separate
`sys refresh --dry-run` because generated scripts can still reflect the interrupted change.
Sys pre and post surround user commands. Moving intact blocks across user lines preserves their
bytes and records a position-sensitive identity; rollback keeps the backup if later edits make
the old insertion points ambiguous. A repeated profile toggle with no state or file change
leaves the receipt and its timestamp untouched. Its Plan grants file and journal access for the
prepared effects only. Disabling an integration reviews the code that remains enabled. With no
remaining integration, external base delivery uses the snapshot-bound `sys/profile/<os>` identity.
Bootstrap preview checks whether the selected shell supports composition before reporting readiness.

Schema 3 replaces changed generated phases in place and removes obsolete loaders
before deleting scripts. External base code retains `sys/profile/<os>` trust.
Delivery remains outside managed recovery. During state migration only, preserve
divergent and unbased originals before publication, verify the resulting files and
loaders, then remove disposable baselines and advance the runtime schema (ADR 0236).

## Workspace environment export

The workspace facade routes dotenv import/export to `workspace/dotenv.rs`, sealing to
`workspace/sealing.rs`, local execution to `workspace/run.rs`, and immutable broker requests to
`workspace/broker_snapshot.rs`. Model validation, full source compilation and encrypted cache IO
have separate modules. The local hybrid preference/cache path remains local-only; broker capture
and release never load personal preferences. Shared `sources.rs` and `SensitiveValues` continue to
own precedence and plaintext lifetimes (ADR 0115).

Dotenv import runs before config loading. Preview and apply check every selected destination
before the first write, including on forced replacement. After skipping missing sources, compare
case-only destination variants against the exact source directory entries. Both source lookups
must have distinct entries to justify writing both names in the same directory.
`shine env workspace export --format dotenv` captures the same ordered source files as `env run`.
Both commands skip missing layers and report unreadable or non-regular sources.
Export excludes inherited process variables and `--with` injection.
The default path parses only `[plain]` values and does not decrypt payloads; a later
secret declaration removes any earlier plain value with the same key. `--include-secrets` switches
to the normal sealed-source compiler, then writes the standalone plaintext result through an atomic
owner-only file on Unix. Export never edits or removes the workspace definition or source files.
Local run, export and broker release share a pure resolver of the winning declaration and source
index. The sealed compiler still validates/decrypts every source, including shadowed declarations.
The ordered-source regression uses `capture_sources` then `compile_captured_sources`, shared with
workspace run, instead of the retired test-only export forwarding method (ADR 0140).
Compiled/explicit maps own their cleanup through `SensitiveValues`; serialized dotenv and decrypted
cache plaintext use `Zeroizing`. Errors and cancelled consumers drop the same guards. Child execution
drops its owned maps before propagating a nonzero process status (ADR 0114).
Within one `env run`, aliases of the same explicit encrypted source reuse its first target's
decrypted value. Each invocation performs its own lookup and decryption.
An early `symlink_metadata` check diagnoses existing output entries. Bind actual exports to
the checked parent before decryption. Core's `write_checked` verifies that parent again after
staging and syncing. Without `--force`, publication atomically rejects any existing destination,
including a competing writer during decryption. Force permits replacement. Cleanup checks
staging identity, and secret bytes are private from the first write on Unix.
Serialization uses literal double, single, or backtick quotes with an absent delimiter, never
JSON-style escaping. Double quotes are used only without literal backslashes or double quotes.
Dollar signs, CR, NUL, an odd number of consecutive trailing backslashes, and values without
a safe delimiter fail before publication because Node and Bun dotenv readers cannot preserve
them with the same escaping rules. Import likewise
rejects dollar syntax, including bare `$NAME`; unquoted hashes start comments. Import recognizes
single-line backtick delimiters before comment parsing and preserves their literal content;
unterminated/multiline quotes and non-comment trailing content fail before publication.

## Sys bootstrap (`shine sys bootstrap`)

Sys driver/status types, receipts, resource outcomes, `sys-manifest.toml`, split-DNS, bootstrap,
and profile orchestration are Core-owned. Managed mutations return Contract v1; bootstrap and
profile retain their separate typed domain reports.

Core selection resolves explicit ordered items, a named selection profile, or the existing
interactive/default path through the interaction port. Explicit items accept only `mode = "init"`,
deduplicate by first occurrence, and never widen to sibling items.
After complete manifest validation, automatic selection and default Sys lists use
`SysItem::matches_shell` against the captured target shell. No integration means unrestricted;
otherwise any integration's `shells` may match. Explicit items bypass this projection. Named/default
profiles preserve order and source, including a valid empty result; filtering cannot hide missing
default profiles or invalid names. The CLI retains the initial selection source for display while
approved execution still receives only exact reviewed IDs (ADR 0173).
Bootstrap preview lists startup files from reviewed user-target writes, including retained loaders.
Installer execution permissions appear separately in the command review. Static authoring can still
describe a custom Sys category in memory without choosing a native startup file.

`sys_bootstrap.rs` retains the batch/item coordinator. Private `selection.rs`, `provider.rs`,
`detection.rs` and `execution.rs` own selection, named fixed provider invocations, presence probes and
bounded installer/result handling. Provider preview and administrator requirements use the same
invocation description. Every selected item and composed profile is preflighted before the first
probe/installer or administrator prompt; execution stops after the first failed item. Successful
items retain their existing additive profile and receipt handling (ADR 0128).

Before each Homebrew formula or cask install, execution resolves `brew` using the same executable
search as command detection. Captured PATH entries take precedence over fallback directories.
This lets an earlier item in the batch install Homebrew without a shell restart. Preview and
command permissions keep the fixed provider name `brew`.

`dpkg` detection shares the status-file parser in `sys_dpkg.rs` between planning and execution.
Planning reads and hashes `/var/lib/dpkg/status` without running package commands; revalidation
rejects approval if those bytes changed. Required packages must be fully installed and conflicting
packages absent or configuration-only before the installer is skipped (ADR 0170).

Every executable sys manifest declares `version = 2`. Each init item has both `[items.detect]` and
`[items.install]`; Rust performs the read-only detection, invokes a fixed Homebrew/APT/pacman/Winget
provider argv or one per-item script, limits runtime and retained logs, detects again, and produces the
canonical `sys/<item>` outcome. Installers drain both streams to bounded 64 KiB tails, report
truncation, and preserve their exit status even when logs overflow; detection retains strict output
limits (ADR 0161). Optional version probes time out after 3 seconds and run without a Unix
controlling terminal; errors retain command presence and fall back to its path. Installers keep
their existing foreground terminal handoff. A bounded Host output channel also forwards installer chunks to Core line events
while the process runs. Core distinguishes LF/CRLF completion, bare-CR progress and bounded partial
fragments, flushes partial prompts and emits periodic presentation ticks;
CLI tags child output by item and its own status with `[shine]`, without replaying the
retained tail. Profile diagnostics still render once at completion (ADR 0162). CLI installer
rendering keeps bounded per-stream SGR state, filters terminal commands and isolates styles from
source labels. A frontend-supplied cosmetic preference enables Cargo colors through the existing
installer env/sudo paths without overriding explicit color settings (ADR 0163). The CLI owns one
bounded live row, interleaves normal logs without overwriting them and falls back to append-only
logs outside a capable TTY. Cargo progress defaults use the same explicit cosmetic path (ADR 0164). A v1 or unknown manifest version fails before detection, elevation,
installer execution, or profile writes.

Inspection, preview, preflight, and profile composition read the immutable Sys snapshot without
materializing it. Script existence is proven by the logical snapshot entry. After authorization,
script execution creates a private `<shine_dir>/runtime/sys/<os-id>/<invocation>/` copy of the
captured category, restores captured helper executable intent, and runs that copy. It removes only
its own invocation after success or error; other invocations and legacy runtime files remain untouched.
Creation and cleanup permissions share the category runtime scope; random IDs never enter the Plan.
Neither external-source paths nor `Path::is_file` can reopen ambient preset state after capture.
Bounded Unix processes have cancellation guards for their process groups; inherited foreground
terminal input is handed to the child and restored after it finishes or is cancelled (ADR 0100).

Arch's pacman provider uses `-S --needed --noconfirm` with one validated package identifier.
It never refreshes sync databases or upgrades the system. Root execution bypasses sudo; other
users retain the same administrator approval and proxy forwarding as APT. Users must complete
normal Arch full-system maintenance before installing missing packages (ADR 0167).

Pure software selection skips profile composition and locking. A successful or
already detected integration contributes to the retained enabled set. Recheck
startup snapshots and permissions after installation and save intent before
publishing the owner, generated phases or loaders (ADR 0235). Compose by phase,
priority and declaration order. Login runs at the end of macOS Zsh `~/.zprofile`.
Retain the current owner through removal of every loader and script (ADR 0234).
Review current bytes and permissions before each replacement.

Shine does not run update checks for bootstrap software. Homebrew, APT, pacman, Winget, mise, rustup, or
the applicable upstream tool owns package versions and upgrades. Global `shine update` / `shine
upgrade` remain limited to Shine configuration and managed sys resources.

Top-level `shine list` reads current-OS entries with `managed = true` directly from
`sys-manifest.toml` for its installed-only `System Configs` section. It does not call the live
desired-state checker; `shine update` remains responsible for showing only pending managed
changes.

## Maintenance advisories (`shine state check` / interactive invocation)

`cli/src/maintenance/` owns this advisory flow independently of the version gate:

1. Before normal config loading, eligible terminal-stderr invocations derive a scope from the
   selected absolute config root, effective user and home, and platform. On Linux an absolute
   `XDG_CONFIG_HOME` also scopes the systemd registration probe and cache. No Presets or
   secrets are loaded. `state check` and the hidden worker route before config loading as well.
2. Under a nonblocking state lock, load the private atomic cache in
   `<shine_dir>/maintenance/<scope-hash>/checks.json`. The maintenance directory can be
   an alias. The scope must stay directly below its resolved root for writes and locking.
   Missing/corrupt/foreign-build state is a miss.
   Rules choose every invocation/minute/hour/day independently from inline/background execution.
3. Snapshot existing background findings and reserve due heavy rules with a ticket and 120-second
   lease. Release the lock before observing registration files (100 ms limit) or native processes.
4. Commit inline results only if the generation still matches; deduplicate findings by action and
   remind at most daily on stderr. Only background findings already present at invocation start
   are eligible. Spawn the current executable's hidden worker with absolute config scope and ticket.
5. The worker detaches its process session/group and stdio, takes a nonblocking worker lock, validates
   pending tickets, and runs read-only native probes (10-second child timeout, bounded output).
   Each result is committed under the state lock only if generation, rule revision and ticket match.
   The whole worker is bounded to 30 seconds; failures retry no sooner than one minute, and lost
   workers become retryable after the lease expires. Locks are never unlinked for reclamation.
6. Explicit `state check` supersedes in-flight work, runs current rules synchronously, reports
   actions confirmed by those probes and counts failures separately. Successful `clear serve`
   advances the generation and resets its action state in the selected config scope, so an older
   worker cannot resurrect a reminder.
   If a newer check or cleanup supersedes an explicit check, it prints a retry warning and exits
   nonzero without a completion summary; it cannot commit its obsolete findings.
7. Only the explicit command also runs [recovery checks](../decisions/0225-recovery-evidence.md)
   outside the maintenance locks. It reports private App files, ordinary App files, Shell and Sys
   even if the advisory cache failed. Recovery results never enter the cache or worker.
   An incomplete recovery check fails the command after all four results. A blocked Plan or
   an individual service probe failure alone leaves the exit status successful.

No advisory worker applies changes, executes Presets, or decides trust/approval/release gates.

## Update check (`shine update` / background check)

`cli/src/update_check/` (`mod.rs` core + cache, `github.rs` API/auth, `upgrade.rs` install flow):

1. Reads `~/.shine/` cache file; if fresh (24 h TTL, `UPDATE_CACHE_TTL`), no network call.
2. Honors a **rate-limit cooldown**: when GitHub returns a rate-limit error, the
   `rate_limited_until_unix_secs` timestamp (per auth mode) is cached and later checks short-circuit
   until it passes.
3. Otherwise fetches the latest release from GitHub and stores it in the cache.
4. Version-check failures are tolerated in `update_check::maybe_notify` (called from `cli/src/dispatch/mod.rs`) —
   a failed check must never break the primary command the user actually ran.

Stable `shine self upgrade` sends an anonymous HEAD to the official repository’s
`releases/latest` page. A first-hop redirect to its stable version tag pins the archive
URL to that release. If tag discovery fails, the existing Releases API supplies the tag
and asset list. Preview uses the API directly for its moving tag and release-body commit.
See [ADR 0175](../decisions/0175-stable-self-upgrade-discovery.md).

`self install` records its explicit or platform-default destination in the user configuration.
`self upgrade` reads that destination for copy synchronization. After acquiring the self-install
lock it rechecks the user settings before release discovery. Both commands skip project
discovery and environment sidecars. Check binary destinations and the self-install
lock before initializing the selected user settings. If a Unix copy needs elevation,
[check the source access bits](../../../cli/src/self_install/binary.rs) before requesting it.
Recheck them before invoking `install` and stop if they changed. This also applies to
copy synchronization after an upgrade. Recheck the original runtime
and held locks after administrator waits and before publishing the copy. The
receipt writer checks them before reading ownership and again in its blocking
publication callback. It retains the self-install lock through publication.
Only the final settings save acquires the configuration lock.
Explicit stable selection rejects a lower major version before downloading the archive.
Stable and preview upgrades run the staged program with `--version` before moving the
current executable. Check the reported major against the running CLI even for the
rolling Preview tag. Use that same version in the report. Recheck the original runtime and self-install
lock after download and probing, before moving the executable to its unique
backup and before publishing, restoring or retiring that backup. If ownership
is lost, preserve the backup for inspection. Never replace an intervening file. Only successful publication proceeds to receipt updates
and synchronization of the configured copy.

## Git-managed preset pull

`git_pull.rs::handle_pull` selects `presets_dir` only for an external base and independently
includes any manually linked overlay (`presets_overlay_dir`). An implicit state-local base
needs a local `.git` directory or a gitfile bound back to this worktree, and a matching
physical root outside the runtime's ancestors. Explicit sources may resolve
to a parent checkout. Shine de-duplicates repositories and validates every worktree.
Check the worktree, Git directory and common directory against the mirror before
`git status` can refresh the index and again before `git pull --ff-only`. Dirty worktrees, detached HEADs, missing upstreams,
and pull failures stop the operation. Pulling, unlinking and replacing an overlay resolve source
settings without loading environment sidecars. Manual links validate the new overlay's environment
file before saving. `update --pull` and `upgrade --pull` pull first, reload
the user view, then check or apply presets so updated overlay values take effect
immediately. Successful pulls are summarized as one line per repository (commit range plus short
file stats), while raw Git progress is hidden unless the parent update/upgrade command is verbose.
Failed pulls always include captured Git diagnostics; non-Git and duplicate sources are only shown
verbosely.

A **shine-managed Git overlay** (`presets_overlay_git`) is handled separately, *before* the
fast-forward loop, by `git_pull::sync_overlay_selection` against `<shine_dir>/overlay`. On first use
it validates the UTF-8 path and clones `--depth 1` into a fresh private sibling. Verify the
directory identity and standalone checkout before publishing into an absent destination.
Failure cleanup can remove only the original empty staging directory. A verified same-source
checkout **force-mirrors** the configured URL and branch (remote `HEAD` when omitted).
Check the selected settings after waiting for the lifecycle lock. Retain the
runtime, checkout and `.git` directory identities. Recheck them and the held App
lock before fetch, reset, clean and recording the binding. Fetch depth 1,
recheck the binding and verify the settings again before each destructive step. Run
`git reset --hard FETCH_HEAD` and `git clean -ffdx`, so the checkout equals the remote tip even
across rebases/force-pushes, discarding tracked edits, untracked/ignored files and nested repositories
(the managed overlay is read-only by design). Before fetch and again before reset/clean, verify that
the managed directory and its `.git` entry are ordinary directories and that Git's canonical
worktree/metadata roots match them exactly. Reject parent-repository discovery, linked checkouts
and worktree metadata files. Git subprocesses remove inherited repository selectors while retaining
transport/authentication settings.
The fetch runs before the reset, so an unreachable remote leaves the previous checkout intact and
usable. `shine preset overlay link --git <url>` resolves local relative paths from the invoking
directory before saving, preserves remote addresses, and clones using the saved source.
Both manual and Git links edit the user selection regardless of cwd. For a new selector or
unverified binding, verify a fresh clone, preserve the former checkout in a reserved sibling
and verify the published checkout before saving the new selection. A private switch
record precedes the first rename. After termination, standalone `preset pull` checks
the saved selection and recorded identities under both locks, restores the original
layout or verifies the published clone, then exits before any synchronization.
Conflicts preserve the record and both copies. Carry the verified
selector with the captured snapshot into development trust. Info and pull ignore legacy
project links, even for a first clone. Unlink preserves the checkout.
`configured_targets` deliberately excludes the managed dir from the fast-forward path. See
[ADR 0010](../decisions/0010-git-managed-overlay.md).

## Config discovery

Trust listing and revocation run before initialization and release checks. Listing compares
grants against user sources. Revocation needs only the selected store and its lock. App,
Shell and Sys recovery load user settings without initializing directories or resolving Env
sidecars. Missing preset roots remain permissible through review and execution.
Standalone Sys recovery and targeted legacy file removal bind configuration and paths
without capturing preset contents. App, Shell and mixed reviews retain source checks.
Legacy item info can read the winning metadata for a diagnostic but plans removal by receipt.

Project-dependent loaders, initialization and migration share the same fallible ancestor
lookup. A selected project that disappears before capture requires a retry. Completion and
Preset migration share the minimal source reader, including the regular-file checks used
by full loading. Completion suppresses affected candidates on error. Migration reports the
error before preparing edits.

Normal startup and dynamic completion [anchor path overrides](../decisions/0188-runtime-paths-and-implicit-pulls.md)
before discovery. A completed `--config-dir` wins over the environment. Child processes
inherit absolute overrides. Shell install/info candidates combine base and overlay filenames and read the
effective manifest for each category. Selection shares the catalog's platform, Shell and
command naming rules. Updating an installed Shell target uses category and command identities
from the selected state's Shell receipt, including commands whose source has been removed.

[User command inputs](../decisions/0192-user-command-inputs.md) select `SHINE_PRESETS`,
then the saved user source. The [fallback](../decisions/0197-source-selection-and-interrupted-rebinds.md)
is Embedded at the default location and state-local presets elsewhere. Inspection
and previews do not initialize state, spawn advisory workers or populate release caches.
Schema warnings use the already loaded user schema. Proxy launch omits migration reminders
to preserve the target's stderr. Registry-only commands never reopen the user configuration.
Execution commands retain separate project discovery. `Config` saves use
`shine_core::sync_table`; directed key edits use `toml_edit`. Both preserve TOML comments. CLI runtime assembly makes selected roots
lexically absolute before snapshot capture and planning; it does not resolve ordinary directory
symlinks or require missing destinations to exist. RealHost metadata rejects special filesystem
entries, so capture cannot open a FIFO, socket, or device as a regular preset payload.

`state migrate` selects the nearest project and the explicit or nearest Workspace.
It builds the [same plan](../decisions/0222-migration-and-external-observations.md)
for preview and apply, including the stale cache and the final user configuration.
For a nonempty plan, [check recovery dependencies](../decisions/0226-migration-recovery-dependencies.md)
before cleanup. A project or Workspace edit requires the App lifecycle lock first.
For an [explicit project disable conversion](../decisions/0227-project-disable-migration.md),
take the proxy lifecycle lock next. Recheck the manifest bytes, current launchers
and target identities together with the original user and project inputs.
Acquire the runtime configuration lock last and only once. Recheck the selection,
missing inputs, original bytes and recovery journals after each wait and before
publication. Retain the locks through cleanup and the last changed file. Each
publication updates the expected contents for the next check. A retry starts from disk.

A managed mirror switch takes the App lock, then the runtime configuration lock.
Keep the latter from the selection recheck through digest capture and journal
publication. Release it before the directory moves and Git verification.
Recheck the runtime and App lock before each directory move, including automatic
rollback, and before removing the journal. A failed configuration save can still
roll back under a valid App lock. Loss of that lock leaves the current layout
and journal for a fresh `shine preset pull`.
Until recovery or commit, other writers must preserve the original user file.
Check for a pending journal under the configuration lock before a proxy group
changes any file and before publishing new settings. Only the matching switch
can save its selection after verifying the journal and checkout layout.
Managed mirror recovery verifies the published source with Git under the App lock
before acquiring the configuration lock. It rechecks the journal, configuration,
checkout layout and local reference evidence before retiring the journal.

Local Preset/overlay link commands require representable native operands before optional creation,
expand through the captured config home, and reject unrepresentable canonical results before the
existing config save. Full expansion reports an invalid home only when the input actually uses it;
neither operand nor home conversion can select a replacement-character sibling.

Preflight the user destination and lock before creating a local link directory
or starting a managed link's Git operations. Recheck the source under the configuration lock and again
after staging. For local links, verify the canonical directory and its identity, plus
the validated Env input for a manual overlay. For the first Git link, verify that the
mirror is still absent. For a managed checkout, compare its identity, local Git
evidence and switch record with the selection verified under the App lock.

On first use, initializing loaders recheck a missing global config under the runtime configuration lock.
If still absent, they prepare the selected runtime directories before publishing defaults
with a private create-only write. When another writer wins, loaders reload the global config
within the originally selected scope. Export also repeats its overlay and destination preflight.

Env resolution captures and validates every selected file. The user view merges builtin defaults
→ user overlay → global `[env]` → global env file. The [execution view](../decisions/0198-project-execution-fields.md)
appends nearest project `[env]` → project env file. Only encryption backend and recipients
can supplement these values. Legacy proxy rules and retired field markers restrict use.
Strings and detailed entries missing `description` inherit descriptions independently of
values; explicit empty descriptions clear them. Config retains raw layers, effective values, value
and description provenance, and input preimages. Builtins never persist during initialization or
unrelated saves. User saves apply deltas against raw definitions, including equal-value pending
edits. Project writes edit the captured TOML directly. `shine init` creates only `[env]` and
reports an existing Env sidecar without reading or changing it. It may create the runtime
directory and configuration lock, without initializing user settings or presets.

Env list/get/explain and directed writes load without runtime initialization or advisory workers.
Explain uses captured user layers for the shared source when the project overrides a value.
Only a change to the effective user value prompts a preset check.
Runtime assembly copies the already resolved `Config.env` exactly once. Read adapters use
`EnvConfig::from_config` synchronously; they do not reload or initialize env configuration after
capture. Core exposes no general mutable Context to CLI adapters. Sys bootstrap may supply an
explicit proxy map with the consuming `with_proxy_env` assembly method; review and fresh approval
validation bind those inputs as before (ADR 0113).
Write options choose scope and file independently of the current source. Preflight protects
implicit shadowed writes and rejects retired force. Check the actual parent of every directed
target against the [reserved mirror](../decisions/0194-overlay-reservation-and-clone-staging.md)
and inspect the lock entry before encryption. Capture the target and configuration inputs.
For [directed encryption](../decisions/0207-directed-encryption-scope.md), resolve the exact
`--from` key in the captured view and compare its value layer with the planned destination.
Reject a missing or out-of-scope value before probing tools. Stdin bypasses this lookup.
Printing ciphertext without a destination uses user settings.
Encryption runs outside locks. Commit takes the
[runtime configuration lock](../decisions/0223-runtime-configuration-lock.md),
rechecks the destination before creating missing parents and validates inputs and context.
The blocking writer retains the [guard](../decisions/0221-config-publication-guards.md)
and repeats these checks after private staging. Config saves, proxy config mutations
and recipient migrations coordinate on that same lock.
Deletion requires a target-local definition and reveals inheritance; it never seeks another layer.
Post-save reload verifies the selected file and reports effective provenance and value change.
[Explicit global edits](../decisions/0189-global-env-write-inputs.md) and manual overlay edits use the user view throughout.
After successful verification they inspect only the two project Env layers for overrides.
A failed advisory inspection warns. A failed required reload reports that saving already occurred.
External editors/Git are not transactionally locked.
See [ADR 0109](../decisions/0109-env-baseline-and-directed-writes.md).

## CLI preset asset reads and export

Config loading resolves overlay roots on its own `Config` instance without registering global
asset state. Manual roots take precedence. A managed checkout can be absent before its first pull.
Only a missing entry permits Env fallback. Reject links, other entry types and inspection
failures. Env writes compare the captured layer set with checkout presence before preflight
completes and again under the write lock.
Env catalog lookup uses the user overlay and base for descriptions and sensitivity.
A legacy project base or overlay declaration hides all values by default without
opening the old catalog. A missing user overlay catalog falls back to the base. An inaccessible selected root or unreadable catalog stops the command before it lists values.
Export opens the selected directory once, follows an explicit root alias and excludes links below it. It finishes
the overlay inventory before creating the destination, skipping an existing nested output by directory identity.
It omits legacy configuration locks and `.shine-seal.lock` without opening or removing them.
Reads use the retained root and the inventoried
source for each name. A forced export to an ancestor checks for outputs that would replace overlay inputs
before initializing state or writing preset files. Export binds the physical output root,
checks it and the output inventory against the reserved mirror after initialization, and
rechecks the root during publication. Before publishing files, export resolves ambiguous names in their destination
directories so initial and forced exports choose the same overlay source. An enumeration error or
a failed read of a selected overlay file is reported.
The env catalog's full-external mode reads the external base when the overlay lacks a catalog.
General initialization creates only managed preset directories. An explicitly selected external root must open. A missing catalog within that root, or a state-default
presets directory awaiting first use, yields an empty catalog. Full-external mode permits a catalog
link to a regular file and resolves relative links from the opened directory.
Export selects embedded assets plus overlay, even with a full external source. It leaves
the external tree and configuration lock files out of the inventory. `preset copy` and Core bootstrap use the
pristine embedded APIs. Template creation and built-in copy run before config loading.
Copy and export check the full inventory against the runtime mirror and
[reserved controls](../decisions/0220-reserved-configuration-lock.md) before creating
output directories. They check parent types before writing the first file and recheck
the destination and directory binding at publication through Core's checked writer.
Export checks native name-probe directories before creating markers.
New overlay output files take executable intent from the same open
file as their bytes. Template creation stages the complete file before exclusive publication or
forced replacement. These CLI readers are live views; Core lifecycle execution continues to use
host-captured immutable snapshots. Catalog and desired-state operations require explicitly selected roots;
receipt-based inventory, uninstall and recovery can read installed state after a source moves. Runtime capture and authoring traverse opened directories, take
bytes and executable intent from each open file, and check that logical paths form a relative tree.
Packing uses those same observations for file modes and excluded entries. See [ADR 0119](../decisions/0119-explicit-preset-asset-readers.md).

## Dynamic shell completion

`main.rs` calls `completion::complete_from_env` before Clap parsing, Tokio startup, config
initialization, schema warnings, or update checks. Registration and each Tab request build the
Clap command graph and attach dynamic candidates for active preset resources, recorded sys items,
and saved tasks. Receipt-only update and Sys uninstall candidates read the selected registry directly.
Source candidates use `config::discover_runtime_paths_read_only`, which mirrors
user preset and overlay selection synchronously without creating `~/.shine`, then read
only the small preset metadata or runtime manifest needed for the active argument. Parse or I/O
failures are tolerated and never break the user's shell.
Embedded category enumeration uses pristine APIs, then adds names from the explicitly discovered
overlay. Loading another `Config` in the same process cannot change those sources.
App and Shell install candidates come from the active sources. Uninstall also merges App
categories and Shell category/command pairs from receipts before formatting each command's
operands. If discovery or overlay enumeration fails, omit the affected source candidates.
Only a confirmed missing overlay entry permits inheriting base metadata. Independently read the
selected runtime's App, Shell and Sys manifests as regular files with nonblocking opens on Unix.
App categories include those recorded only in the private secret-file manifest,
read with the usual ownership and permission checks. App file aliases remain available for
targeted inspection and update.
Full-external mode collects category names from its filesystem base and overlay. App artifact and
refresh completion use the winning `app/<category>/shine.toml`. An overlay containing only data
files inherits the base manifest. Sys preset IDs come from the effective manifest for the current OS.
A damaged managed checkout stops source discovery for both completion and migration.
File-group completion passes the `--workspace` operand before the cursor to the same workspace
finder and parser as execution. An unreadable or invalid workspace yields no file-group candidates.
Completion does not load trust state.

## Environment command runner

Local Workspace cryptography starts with user settings. After selecting the definition,
`Config::workspace_settings` discovers the nearest project from its resolved directory.
Standalone seal uses the source directory. Only a selected Workspace supplies personal
hybrid preferences. Previews without mappings and plaintext-only dotenv exports skip
project discovery. See [ADR 0208](../decisions/0208-workspace-encryption-owner.md).

With `--with`, keep the caller's layered Env and user decryption preference for explicit
values. Rebuild Workspace defaults from matching user settings if a caller project was
loaded. Without `--with`, local age identity selection still checks the caller's
historical declaration without applying its Env or encryption defaults. Share the
identity decision across both views and recheck each project's discovery and captured
configuration after confirmation, including an initially absent project.

`env/workspace.rs::handle_run` optionally loads and merges workspace environment sources, then
adds each repeated `--with KEY[=ALIAS]` value from the active config `[env]`. Explicit values use
the same lookup as `env secret export` (`KEY_SECRET` decrypted first, then plaintext `KEY`) and override
both workspace values and inherited process variables. Without a discovered or explicit
workspace, at least one `--with` is required. The merged environment is applied only to the
spawned child process, whose exit status is propagated by Shine.

## Transparent environment proxies

Launcher planning resolves the selected runtime root and rejects redirection of its
`bin` directory. The CLI rejects project installation during argument parsing. Install
and removal take `proxy-lifecycle.lock`, then the runtime configuration lock. They read
the rule file, manifest and all launchers once to prepare the changes, including missing
entries and Unix modes. Check the whole group against the
[previous installation](../decisions/0211-proxy-launcher-ownership.md). Explicit management
tolerates missing members. Only a complete runtime-bound set can run.

Self removal passes the initial runtime directory observation to every proxy command
in both preview and application. Preview takes no write locks. For application, release both locks
before displaying the command and asking for confirmation. Reacquire in the same order
and compare every planned input before changing anything. Both removal paths delete
the launchers first, then the user rule, then the receipt. Project entries remain.
On reported failure, [restore in reverse order](../decisions/0212-proxy-mutation-and-recovery.md)
under the same locks.

`shine env proxy install <command> --with KEY` reviews the discovered target, mappings,
source and retained user switch outside the locks. For a rebind, require an exact
`--expect-target` or terminal confirmation. Recheck the target and captured inputs.
[Publish](../decisions/0218-proxy-publication.md) the new user rule before the receipt
and launchers. Only a template migration adds a temporary receipt with evidence of the
old set. Replace it with the final receipt after checking the complete set.
New launchers identify the installation and command. The original absolute executable
path lives in the receipt. Existing target arguments including a literal `--` pass through.
Dispatch keeps user rules and
[legacy project restrictions](../decisions/0191-legacy-proxy-restrictions.md) separate.
Listing and execution check both scopes, including when the user rule is disabled.
Listing also includes recorded installations without rules. A legacy receipt
without a user rule can represent pass-through outside the original project.
Check the runtime-bound launcher set and that the recorded target still exists
as a file before reporting that mode. Execution repeats the full target checks.
Read the receipt for the selected command and verify any
[bound authorization](../decisions/0213-proxy-grant-binding.md) against the unique
user rule. Check an enabled rule against the receipt before opening Env sidecars.
A project disable cannot hide a missing or inconsistent grant.
The historical `--target` route rejects even matching bound grants. Legacy pass-through
requires an exact match to the original absolute path spelling. The separate
[`__launch` entry](../decisions/0217-proxy-launch-protocol.md) instead requires a bound
grant, its complete launcher set and an explicit absolute runtime. Decode the
Windows launcher's Base64 path before startup selects the runtime. The entry obtains
the target from the verified manifest. Both routes preserve disabled pass-through.
Duplicate rules or an enabled project mapping block that command. An enabled legacy
mapping stops before decryption and child launch under [ADR 0200](../decisions/0200-automatic-injection-during-migration.md).
Only an enabled bound invocation resolves Env layers. Legacy refusals still
check project restrictions without starting Git for an overlay.
[Execution](../decisions/0214-proxy-execution-locks.md)
captures user settings, receipt, launchers and target under the lifecycle and runtime
configuration locks. Discover the project and resolve any Env layers outside both.
During [preparation](../decisions/0219-bound-proxy-activation.md), pass the active
command names to internal Git, GPG and age calls. If PATH redirects a call to an
already active wrapper, stop before preparing its values again. Disabled rules
still skip preparation.
Reacquire the locks, rediscover the nearest project and compare all captured inputs
before spawning. Release both locks before waiting for exit.
[Target inspection](../decisions/0210-proxy-target-discovery.md) filters PATH candidates and
checks the recorded target again before launch. Compare the resolved location and directory
identity across configuration and launcher reads, then execute the original absolute path.

[Bound value preparation](../decisions/0216-proxy-value-selection.md) runs only for
the verified bound entry. Evaluate the project layers first. Capture user layers only for
permitted inheritance. Check all selected ciphertexts and identity requirements before
decrypting into the same sensitive buffer used by explicit mappings. Verify managed
overlay HEAD outside the locks. Under both locks recheck local Git evidence including
the branch reference, the selected inputs and the target's file identity. Add only
the requested aliases to the child at [verified launch](../decisions/0219-bound-proxy-activation.md).

User installation, removal and toggles skip project discovery. Listing, project edits and
advisory post-toggle inspection retain project lookup. None load Env sidecars.
Listing and post-toggle inspection report the same binding conflicts as blocked.
If either configuration or manifest cannot be read after saving, warn without
failing the toggle. Read [project restrictions](../decisions/0215-project-proxy-restrictions.md)
from both legacy entries and `[proxy].disable`. Only the user rule supplies mappings.
For a bound command without a legacy entry, add or remove only its name in the
disable list after verifying the grant and launchers. For legacy authorizations,
use the compatible disabled shape. Ordinary enable cannot lift a legacy restriction.

Toggles take the lifecycle lock before the runtime configuration lock. Recheck the original
inputs, including the user rule for a project edit, before publication. Perform
post-save inspection outside both locks.
Rule writes patch the selected TOML entry in place in either array-of-tables or inline-array
form. Reject duplicate entries for the selected command before changing its rule or
installation. Reinstallation keeps the previous switch. A toggle with no effective
edit to the selected layer preserves its original bytes.
Only first creation of the global config stamps the current runtime schema.

After waiting for the child, proxy execution uses `proc::finish_command_status`, shared with
environment commands, Live Bun, SSH and tasks. Each caller completes its own cleanup first.
Numeric exit codes remain unchanged and Unix signal termination becomes `128 + signal`.
Spawn errors retain their existing context and child streams remain inherited.

## SSH transfer control channel

The SSH agent listener retains the tracked task set. `agent/connection.rs` performs the unchanged
Hello/version exchange and checks tokens before status, transfer or broker dispatch. Broker
authorization and nonce replay protection remain in `ssh/broker.rs`; tokens alone release no
secret. `agent/transfer.rs` handles path resolution, tool probes and preview.
`transfer/argv.rs` selects the initial tool and builds operands from wire paths and
connection options from trusted session context. Only a private Unix master enables
the remote rsync probe. `transfer/relay.rs` owns child supervision (ADR 0126).

For a real transfer the receiving side checks the destination before probing
tools (download) or contacting the agent (upload), then again before handing off.
The local agent retains the session runtime in memory. The remote client uses its
own selected runtime. Check the resulting basename for a literal source copied
into a directory. A glob or a trailing slash can cover the destination tree.
Rsync expands patterns only in sources and skips lock names in both directions.
SCP has no exclusion filters and runs without recursion. After final tool selection,
the agent checks expanded SCP upload basenames against the original literal filename.
Preview remains available.

Transfer control connections monitor peer closure concurrently with child output and final wait.
Failure terminates and reaps the local transfer child, and cancellation drops a child guard. Unix
children have a dedicated process group so cleanup also terminates descendants. Already-copied
files remain the transfer tool's responsibility; Shine does not roll them back.

POSIX-remote SSH checks the session destination before forwarding secrets. Exclusive
directory creation and a retained directory handle precede listener setup. On an SSH
spawn/wait result, the handler stops and awaits the accept loop, drains transfers and drops
the guard before returning an error or propagating the exit status. Setup failures also
drop the guard. Cleanup rechecks the reserved mirror, directory, context and local socket
identities and only removes an empty directory. Literal IPv6 destinations select SCP,
whose bracketed operand preserves the full address and optional user/zone. This avoids
the macOS system rsync parser's first-colon split.

## SSH environment forwarding

`ssh/arguments.rs` parses the option/destination/command boundary into a named local result and
builds transport argv without reinterpreting user options. `ssh/command.rs` owns pure POSIX quoting
and UTF-16LE/Base64 PowerShell wrapping. The session facade keeps capture, broker setup, listener
ownership, PID handoff, Ctrl-C handling, shutdown and exit propagation (ADR 0130).

On POSIX remotes the wrapper keeps a parent `sh` alive while a subshell execs the command
or login shell. The parent records the socket's device and inode with GNU or BSD `stat`.
Its exit trap checks the same owned socket before unlinking it. After a disconnect the
listener can close first. The trap may wait for the foreground child to exit.

`ssh::handle_ssh` resolves each `--with KEY[=ALIAS]` from the exact plaintext key in the active
config `[env]`; it never performs the secret-first fallback used by `env run`. Each
`--with-secret KEY[=ALIAS]` instead loads `KEY_SECRET` and decrypts it through the tag-routed
secret backend. Duplicate aliases and Shine's own SSH/session variable names are rejected. The
default `--remote-shell posix` flow joins the resolved map, `SHINE_SSH_*`, and terminal-theme hint
in the quoted `env ... sh -c` wrapper and creates the transfer listener/`-R` channel. The explicit
`--remote-shell windows` flow instead encodes a PowerShell script as UTF-16LE Base64, probes for
`pwsh.exe` (PowerShell 7), and falls back to `powershell.exe` (Windows PowerShell 5.1); it sets only
the session hint, theme, and selected variables and creates no listener, reverse forward, or
`shine local` channel. Its interactive child loads the selected PowerShell's normal profile so
managed PATH entries and source-command wrappers are available; an explicit remote command keeps
`-NoProfile` for deterministic execution. Explicit commands [default to no PTY](../decisions/0232-windows-ssh-command-status.md)
and propagate native status through the outer shell. Values are session-only but
necessarily exposed in process argv/environments on the local and remote hosts; see
[ADR 0014](../decisions/0014-explicit-ssh-env-forwarding.md) and
[ADR 0015](../decisions/0015-windows-ssh-environment-forwarding.md).

## SSH on-demand secret broker

`shine ssh --secret-broker` attaches a local `ssh::broker::BrokerSession` to the existing reverse
control channel. Serving requires [identity review](../decisions/0199-age-identity-review.md)
before opening the session, even without named mappings. Inspection and enrollment skip it.
This path omits Env sidecars unless a mapping requires them. The local process freezes the user
policy and identity settings, encrypted direct-secret inputs from the execution view, and
the policy file for the lifetime of that SSH session; private-key operations remain local.
On non-Unix clients the [interaction port](../../../cli/src/ssh/broker/interaction.rs)
rejects local confirmation and display. This blocks direct releases, interactive policy
review and enrollment. A matching policy that needs no prompt has a separate authorization path.
Session mode, exact allow-list/policy matching, nonce claims and the operation lock stay in
`BrokerSession`. A successful
confirmation returns an owning guard that spans subsequent decryption or enrollment persistence;
dropping it restores termios and resumes SSH on success, error or cancellation. The blocking terminal
task also retains its restoration guard if its async caller is cancelled before completion (ADR 0128).

After release authorization, recheck the reviewed identity selection for the entire direct
request or all captured Workspace payloads before invoking any backend. If the implicit
default appeared or disappeared after review, a mixed request stops before even an earlier
GPG item. A GPG-only request needs no age identity check.

For a direct remote request, `shine env run --no-workspace --secret-broker --secret KEY[=ALIAS]
-- <argv>` sends only the requested mapping and argv. The local agent checks the SSH session's
`--allow-secret` list, pauses the interactive SSH child, restores the local TTY for an explicit
confirmation, decrypts only `KEY_SECRET`, and returns the selected values. Direct requests always
confirm, including in a trusted workspace session.

For a workspace request, `env/workspace.rs` reads the workspace and all selected source files once
into a bounded `WorkspaceSnapshot`. The request carries the exact bytes and SHA-256 identities,
mode, complete declared-secret set, requested release mapping, and argv. `env/broker.rs` accepts
only an exact match in `<shine_dir>/ssh-secret-broker.toml`; the local agent then confirms unless
`--trust-remote-session` was explicitly set, decrypts captured sealed payloads, and returns only
policy-approved effective secrets. The remote merges those values with non-secret entries from the same
snapshot bytes through `merge_broker_values` and injects them only into the child process.
The retired standalone plain-value extraction entry has no role in release or merging (ADR 0137).

Both sides preserve source order across plain and secret declarations: later plain suppresses an
earlier secret response, later secret removes an earlier plain value even if unreleased, and only
the winning approved secret source contributes a returned value. The policy still binds complete
source hashes and declared-secret lists, including shadowed declarations.
The shared declaration resolver never filters that policy input. Broker release validates every
captured source and payload before returning approved winners; the existing public map return is
an explicit transfer of plaintext ownership to the broker caller.

`shine ssh --secret-broker-inspect` displays one remote description without decrypting or writing.
`--secret-broker-enroll --trust-remote-metadata` may create a local policy after local confirmation
when the operator explicitly trusts the remote. The safer normal path is
`shine env broker policy add`, generated from a trusted local workspace checkout. See
[ADR 0024](../decisions/0024-ssh-on-demand-secret-broker.md) and the
[secret-broker PRD](../../ssh-secret-broker-prd.md).

Policy describe/add/update/diff accept either explicit repeated `--release KEY` or
`--release-all-declared`. The latter expands the current snapshot into a sorted explicit release
array; no wildcard reaches disk or the wire. Any new declared secret changes the source identity
and fails closed until policy update. When no trusted local checkout exists,
`--secret-broker-enroll --trust-remote-metadata --update-policy NAME` previews a full diff and may
replace exactly one same-mode/same-argv allow while preserving the named policy's local identity
fields; a concurrent local policy edit aborts the write.
Local policy updates use the same exact-target recheck after human confirmation. Every writer
acquires `ssh-secret-broker.lock` before its final store read and retains it through persistence;
unrelated policy changes are merged from that fresh read, never from the review-time store.

For files, `ssh/file_broker.rs` plans local writes and trusted enrollment together. Automatic
enrollment reuses an exact host and descriptor binding under its existing name, including legacy
names. New names hash both fields. A repeated description must match the live record before
reporting that it is current. A changed binding needs a named update on the original host.
The SSH session keeps the local confirmation guard through the shared locked write.

## Personal task runner (`shine task run` / `shine run`)

`task::handle_run` loads `<shine_dir>/tasks.toml` (`task::manifest::TaskManifest`) and checks
that the named task has a nonempty saved program before appending `-- EXTRA...` args. It spawns the program with
`std::process::Command` — **directly, with no shell** — inheriting the caller's stdio and
environment. When the task has an explicit `cwd`, saved as a canonical absolute path by
`task save --cwd`, the handler validates it and sets `Command::current_dir`; missing `cwd` retains
the caller's current directory for backward compatibility. The child's exit code is propagated verbatim (`std::process::exit(code)`; on Unix a
terminating signal becomes `128 + signal`), never wrapped in an anyhow error, so the task's own
exit semantics survive Shine in the middle. `shine run <NAME>` is a top-level alias routed to the
same handler. `task::handle_save` validates the name (`[A-Za-z0-9._-]`, letter/digit start) and
rejects a missing or empty program name, or a duplicate task without `--force`; `info`/`list` render the argv back to a
copy-paste-safe line by shell-quoting shell-significant arguments. Save and delete acquire
`<shine_dir>/tasks.lock` through `FileSystemHost::acquire_operation_lock` before loading the
manifest, retain it through validation and atomic save, and release it without unlinking.
The shared 30-second timeout fails without changing the manifest; reads remain lock-free.

## Secret backend routing (GPG / age)

Both adapters encode/decode Base64 in process using the existing Rust crate; only the encryption
backend and its identity plugins require external commands. Decoding strips ASCII whitespace,
validates standard padded Base64 completely, then writes through an exclusively created
private file handle. Environment, file, cache and hybrid key decryption check the system
temporary path against the selected runtime before backend probes and again before creation.
Cleanup rechecks the destination and file identity. See [ADR 0083](../decisions/0083-in-process-secret-base64.md).

Every call site that decrypts a stored secret (`env secret decrypt`, `env secret export`, workspace
`env secret seal`/`env run`) goes through `secret::decrypt_with_config(ciphertext, config)`, which inspects the
ciphertext for an `age:` or `hybrid:` prefix (`secret::parse_tagged_ciphertext`) and dispatches to
`secret::age`/`secret::gpg` or the authenticated hybrid envelope accordingly; untagged ciphertext is always GPG. Decryption never
reads `Config::secret_backend` — only the tag decides. Single-key `encrypt` selects settings by
[destination](../decisions/0207-directed-encryption-scope.md). Workspace `seal` also consults
`env.encryption`. Both pass the resolved recipients to `secret::encrypt_secret`, whose GPG and
age branches reject empty output before encoding. Only age gets an `age:` prefix. See
[ADR 0008](../decisions/0008-age-secret-backend-tagged-ciphertext.md) for the full rationale.
Shell export resolves `KEY_SECRET` before plaintext `KEY`, decrypts the selected secret through
that route, then rejects NUL before rendering any shell code. Its diagnostic omits the value;
ordinary values keep the existing per-shell quoting, while get/decrypt retain raw output.
PowerShell values with CR/LF or non-ASCII characters instead render as a single ASCII expression
that decodes UTF-8 Base64. This keeps native stdout capture compatible with PowerShell 5.1's line
splitting and legacy console encodings without changing the caller's console or preset helper.
The Unix `shine-env-export` source helper captures output in a subshell, forwards successful code
to eval, and substitutes a literal numeric return on failure without evaluating partial output.
`shine env secret identity init [--touch-id]` generates a local age identity file
(`age-keygen`/`age-plugin-se keygen --recipient-type=tag`), passing a native path in private
staging. Recheck both stage and destination before exclusive publication or forced replacement. Custom-output hints capture the absolute path before keygen runs and
print a TOML assignment only for UTF-8 paths; generation does not apply the hint to config.
`identity list` derives native recipients with `age-keygen -y` and reads public recipient
metadata from hardware stubs. Each row identifies its source file. Encryption and decryption
require age 1.3 or newer. `state migrate` rewrites configured `age1se` recipients to equivalent native `age1tag`
recipients while preserving their decoded public key and leaving ciphertext untouched. The
`--phone` form on Windows and experimental macOS instead invokes the standalone plugin's
transactional setup with explicit `--recipient-type tag` by default (`phone` is opt-in),
preflighting age 1.3 before tag pairing. Preflight the user configuration target
before setup and keep the original runtime observation across the unlocked handoff.
Reload the latest list in that runtime and save under the original target's guard.
Shine validates the requested recipient type, Bech32
encoding and tag public-key structure, and consumes only the versioned public identity-path/recipient result before
atomically appending the stub path to global `age_identities`. `Config::resolved_age_identities()`
merges the user primary path and list, expands the captured home and resolves relative entries
from the user runtime. For identity listing, age or hybrid use, confirm unresolved selections
once before calling tools. App collects actual local release requests across modes and
Workspaces before the first decryption. Recheck inputs and execution project discovery
after the prompt, including an initially absent project. Workspace cache reads propagate
typed identity errors even when selection fails before the prompt. A project declaration can require
review for decryption but never supplies a path. A proxy refuses unresolved selections without
prompting. Shine never discovers or manages phone-plugin TPM/Secure Enclave keys, replay, locator, pairing, recovery, or cleanup state. See
[ADR 0075](../decisions/0075-phone-identity-setup-handoff.md).


All workspace sealing rejects symbolic-link sources (and multiple hard links on Unix) before
capturing any sources and rechecks file type/link count before atomic replacement. Ordinary GPG
encryption and decryption force `--output -`; empty successful encryption output is rejected
before serializing a sealed source, preserving pending plaintext on failure.
The plain-only regression enters `handle_seal` with explicit workspace/file paths, and controlled
backend tests enter `decrypt_with_config`; no separate test sealing orchestration or config-free
decryption wrapper remains (ADR 0137).

Ordinary source sealing checks the lock and candidate destinations against the mirror before
creating its one exclusive lock beside the selected workspace or standalone source.
If the system temporary directory fails the output check, inspect candidate sources for old
payloads before creating the lock. Only decryption needs that directory. Under the lock, capture
the workspace again and reject aliases of the held lock before taking source snapshots.
Check decryption paths, required recipients and the structure of every old hybrid envelope
before any tool, password prompt or replacement. This includes resealing for a different
backend. Each decrypt still checks its own temporary file.
Hybrid sealing resolves exact GPG public encryption keys with option
files disabled and preflights both encryption branches before decrypting old payloads.
A fresh OS-random data key encrypts one payload;
GPG and age wrap its versioned nonce-bound key record. The complete header and wrappers are AEAD
associated data. The blocking publication task retains the seal lock through staging and rename.
For a same-named source in another directory, take a nonblocking shared lock before
reading the batch and recheck that handle against the source at publication.
Its final check includes the held lock's identity, [policy inputs](../decisions/0208-workspace-encryption-owner.md),
Workspace and source bytes. Partial multi-file success is reported, never rolled back over external edits.

Local `hybrid_decrypt_backend` selects one hybrid unwrap after any broker release approval.
Local workspace run/seal/export may override the global default from `shine.config.local.toml`
beside the selected workspace; broker snapshots do not load or transmit this personal file.
Without a preference, capability-only preflight selects a sole candidate or requires a local TTY
choice. A missing known identity plugin excludes age only when every active identity across the
configured files needs a missing known plugin. Selected age decryption passes all identity files
to age. Failure terminates without backend fallback. Runtime captures mode inputs once; hybrid
policy or consumed tags select the local encrypted cache path. It validates captured hybrid wire
structure before selecting/decrypting a cache, freezes the backend, and binds the snapshot, backend
and workspace recipients inside the encrypted cache. Cache writes use only the selected tool;
cache decryption cancellation never retries from sources. See [ADR 0085](../decisions/0085-local-hybrid-preferences-and-cache.md)
for local trust and cache boundaries, and [ADR 0084](../decisions/0084-hybrid-secret-envelope.md)
for the envelope and [ADR 0185](../decisions/0185-env-seal-lock.md) for the seal lock scope.

Cache snapshot hashing now length-prefixes mode, workspace bytes and native paths, records source
count and presence, and hashes present source contents with their lengths under the v2 domain.
Both cache formats reject v1 entries before decryption. Ordinary caches additionally bind
the effective backend and ordered recipients to the snapshot. Both paths validate the
encrypted context and stop on a decryption failure. A miss compiles the captured sources.
Recheck inputs and destination before encryption and during private atomic publication.
Update failure warns and leaves those compiled values available to the command
([ADR 0209](../decisions/0209-workspace-cache-validity.md)).

Hybrid unwrap pipes both tools' diagnostics;
the reader discards them by default or forwards phone QR/opted-in messages live, always enforcing
64 KiB and terminating/reaping on overflow. This does not change the hybrid wire format.

## One-operation external code consent

Trusted human-facing lifecycle review may obtain one-time consent for exact external Preset code
alongside Plan confirmation. CLI confirmation mentions external-code consent only when a typed
external/overlay boundary is listed; internal-only Plans use the ordinary apply question. Temporary grants are private Core runtime state, cleared after review,
and carried only in the non-serializable ApprovedOperation. Execution reinstalls those exact
identities and re-plans against fresh input; changed source, state or configuration rejects approval.
No persistent grant is written. Automatic `--yes` and read-only/AI review use the ordinary path and
remain blocked without persistent trust. Shell live always needs Development trust. Explicit
info/update generator evaluation retains its persistent-grant requirement. Author statements are
review data, not trust identity; env/admin remain per-operation executor contracts. See ADR 0091.

Human review reuses its initial report when no temporary code grants are added. When grants change
the trust inputs, it re-plans before presenting the review. This reuse is local to review: execution
prevalidation, apply-time validation and lock-protected final planning remain independent.

## App code analysis admission

Typed App planning discovers triggered generator/hook/artifact entries, then Core prepares missing
analysis outside the lifecycle lock and re-observes the Plan. Source facts and per-entry evidence
share one command session across frontend review/apply. Locked approved methods only revalidate
prepared evidence; changed source, declarations, environment mappings or entry scope require renewed
preparation/review. Explicit evaluation has the same preparation and launch gates without creating
lifecycle approval. The final script launcher rejects absent/stale/blocking evidence before writing
its UUID invocation snapshot. Cancellation uses parser checks and existing Host process supervision;
normal cleanup and forced-abort residue retain ADR 0092 semantics. See [code analysis](code-analysis.md).

## Self uninstall

Self removal checks for pending recovery before loading the user view for domain plans. Program discovery and destination
cleanup use only the user setting. If proxy removal changes that file, reload and compare
against just the expected rule deletions before reviewing Shell removal.
Preview builds domain uninstall plans and inventories program receipts, service state
and final cleanup candidates. Check the existing program copies and planned writes
against the reserved mirror before applying any domain cleanup. On Windows, when
clearing `self_install_dest`, check that the configuration has exactly one hard link
both here and under the final locks. Backup recovery requires that same condition
during replacement. A stale record for
an absent copy can be removed after reinspection. For a detected legacy HTTP service, the default account configuration
previews removal. A custom configuration directs the user to `shine clear serve` before applying
domain cleanup.
Linked startup files are left for manual inspection. A verified Unix program in a directory
the account cannot modify requires manual removal before domain cleanup. Apply uses each domain's approval, lock and recovery path.
Shell removal waits for final confirmation. Its plan excludes account startup files and covers
generated scripts for all Shell types in the selected configuration. Core takes the App, Shell
and self-install locks in that order and rebuilds the plan. After acquiring the transaction lock,
the CLI rechecks the approved program inventory, startup edits and script hashes before Core writes
the journal. The self-install lock stays held through Shell commit. Before final acquisition,
prepare Git-backed inputs and query the service manager. After contention, release the
locks and repeat the service check and acquisition once. Take the runtime configuration
lock after the account lock even if user settings will stay unchanged. Final cleanup rechecks the
remaining inventory, programs and startup edits under the domain and config locks, then removes
verified copies last. Each startup file publication retains the final locks and checks their
identities and the original file digest again after staging.
Both final inventories carry forward the exact cache scopes skipped by App removal.
They still check other categories and all receipts. A retry starts with a fresh inventory. See [ADR 0165](../decisions/0165-self-uninstall.md).
