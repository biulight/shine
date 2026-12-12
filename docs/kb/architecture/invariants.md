# Invariants

Non-obvious properties that must hold. Breaking any of these has caused (or would cause) real
bugs. Check this list before changing the modules named in each entry.

## Install / uninstall safety

- **App content assessment has one explicit state.** Ready transformed bytes, not evaluated,
  trust required and evaluation failed are mutually exclusive internal variants. Public inspection
  DTOs retain their fields and diagnostic codes; missing/partial/user-modified states take
  precedence for directly installed files. Generator failure preserves last-known-good content and
  receipts, with the existing install-preserved and upgrade-failed report semantics (ADR 0117).
  Named assessment policies keep install preview on transformed static fallback, install explicit,
  upgrade automatic-only and evaluated inspection explicit. Ordinary `inspect_apps` needs only
  filesystem observation; its assessment cannot execute generators or mutate state (ADR 0124).
  Status regressions must exercise the production Core/FrontendService producer, with CLI tests
  retaining row/rendering assertions; test fixtures may seed state but must not substitute a second
  ownership, hash or status algorithm. Missing declared sources fail metadata validation. Ordinary
  inspection reports an unchanged receipt-owned manual-generator file as not-evaluated; directly
  installed missing/partial/user-modified files retain their existing precedence (ADR 0127).
- **Migrated tests exercise the production owner.** Bun dependency, managed JSON and App destination
  regressions use Core snapshot policy, ownership and destination entry points, not retired CLI
  implementations. App data-directory tests use captured context rather than inferring it from HOME;
  legacy full-path annotations pass the same parent-component check as metadata destinations.
  Preserve source-layer admission, receipt/hash and compatibility cases (ADRs 0131, 0132).
  Sys/Shell inventory tests use Frontend inventory and the actual CLI projection; current Shell
  visibility follows available/installed state, not legacy status strings. Upgrade summary tests
  capture the production reporter instead of maintaining a second wording function (ADR 0134).
  Shell description/discovery regressions query Core metadata from captured snapshots; validation
  golden reports come from the production validator, with only asserted temporary paths normalized.
  Do not retain independent scanners or report aggregation inside tests (ADR 0135).
  Asset copy/export and Config file/global-load tests call their production owners. Removal tests
  use approved Shell uninstall. CLI uninstall always requests internal cleanup: extra cache-tree
  files survive targeted Shell removal but are included in whole-shell cleanup. App cleanup removes
  the selected internal category tree, or the entire App tree without a target. Only a reviewed empty App
  manifest may be deleted after ordinary and secret receipts are exhausted and recovery is idle;
  protected/failed receipts retain the schema guard for retry.
  External preset sources remain preserved. Core retains its explicit purge field for Plan binding
  and existing callers; the CLI no longer accepts `--purge` (ADR 0148). Do not revive the retired
  asset-name deletion algorithm (ADR 0136).
  Seal and stored-secret process regressions use `handle_seal` and `decrypt_with_config`; profile
  rendering tests live beside their Core owner so CLI test wrappers do not require public helpers.
  Preserve tag-based decrypt routing and legacy source/recipient cases (ADR 0137).
  Generic harness tests enter Frontend App/Shell inspection with captured inputs and virtual
  state; they must not preserve a second root-plus-path inspection algorithm. CLI lifecycle tests
  pass their confirmation choice explicitly to production approved handlers (ADR 0138).
  App inspection capability and partial-failure tests enter `FrontendService::inspect_apps`.
  Shell profile mutation tests use approved install/uninstall or the completion entry; source
  wrappers derive from installed commands, not caller-supplied test lists. Internal profile and
  App action/generator/hook helpers stay runtime-scoped (ADR 0139).
  Proxy tests use the production installation transaction and preserve project overrides during
  global uninstall. Sys profile tests enter explicit-Host routing/reconciliation, and workspace
  precedence tests compile captured sources. Keep rollback, BOM/CRLF and legacy cases (ADR 0140).
- **Ordinary frontend inspection requires observation capability only.** App, Shell and Sys
  default inspection, including the safe `ReadOnlyFrontend` surface, require only
  `FileSystemObservationHost`. Sys status compares desired metadata with receipts; it must not
  become a live provider or split-DNS probe. Explicit App generator evaluation retains its separate
  trusted entry point and execution bounds. Shared report projection preserves safe errors,
  category selection, status priority and observation order; it grants no approval (ADR 0129).
- **App secret observation is explicit.** Status for a declared secret file requires a
  fingerprint and private-state reader. Inventory and recovery may establish absent state
  through Host metadata. Existing private state requires its reader. A frontend with only
  secret observation cannot decrypt or commit secret resources
  ([ADR 0174](../decisions/0174-app-secret-observation.md)).
- **Incomplete observations and profile attention keep their CLI meaning.** A failed release
  check cannot produce an unqualified `Nothing to update` footer. Explicit Sys profile commands
  render `NeedsAction` as attention rather than enabled/disabled success, and distinguish no-op
  outcomes. Both policies retain their existing non-fatal exit behavior; rendering never changes
  approval, profile merge publication, receipt order or recovery.
- **CLI list presentation preserves query and output timing.** List/update/status query results
  and borrowed view projections are local presentation data. Each command uses one effective
  Preset snapshot for update compatibility, category selection, inspections and detailed diffs.
  The released embedded migration baseline is independent. Explicit generator evaluation reloads
  persistent trust before executing against those same captured bytes. Update derives Shell
  lifecycle outcomes from the inspected rows and queries all domains before printing attention.
  Status prints the Preset note and Shell attention before App/Sys queries; later errors cannot
  erase that output.
  Exact Shell info queries parse the selected category and inspect its receipts, including
  receipt-only commands. Bare command names still require cross-category disambiguation.
  Canonical installed Shell targets resolve before App inspection. Compact and detailed updates
  retain warnings for skipped App relocations and missing managed Sys items. An absent OS manifest
  leaves its managed records visible alongside other updates; invalid metadata still fails inspection.
  Generator failures and deferred notices use individual file inspections across list modes.
  Diff reads stay at their original presentation boundary. Manual refresh and upgrade hints remain
  distinct, generator evaluation stays opt-in, and evaluation failures render before nonzero exit.
  Detailed Shell update diffs compare the entire category snapshot against the captured effective
  Preset, including overlay bytes, additions/removals and Unix executable intent, once per category.
  Print that shared snapshot diff after every selected command row and its details in the category,
  before the next category, including targeted, global and verbose update views. Detailed status
  groups receipt-only siblings with their category too; a category diff cannot split its rows.
  These local-only bytes stay out of public reports; links are never followed and failed detailed
  observations cannot imply no differences. Command-content status remains separate.
  Deduplicate only equal file paths and complete current/desired byte pairs; raw source and rendered
  evidence stay distinct when they differ. Empty-file additions/removals retain their existence rows.
  Global failure labels, detailed status columns and recorded Sys change fields encode controls at
  rendering; widths use the escaped strings. Manual-refresh hints omit copyable commands when
  category/source operands contain controls, without changing the original selected refresh set.
  The available overview captures the base and active overlay once per invocation. It prints
  its Preset notes once and reads Shell, App and Sys metadata from that same snapshot in order.
  A later section's error preserves earlier output. The App-only filter matches `app list`,
  including its notes. Default Sys lists and item lookup parse the current OS manifest; only
  `sys list --all` parses every OS. Item details compare the selected managed record, while
  `sys status` reads the saved results independently of preset availability. Sys completion uses
  the effective current OS manifest for catalog targets and managed records for uninstall.
  Available Shell catalogs use the active snapshot, including built-in-plus-overlay sources.
  Without an external source or active overlay, the embedded catalog retains its state-independent
  metadata path; an invalid trust store must not block listing or change its successful exit.
  Targeted deferred-generator notices follow resolved App category/file references, not unrelated
  Apps or sibling files. Explicit evaluation remains category-scoped with all failures visible and
  fatal; incomplete or failed assessment cannot produce a targeted no-update footer.
  Inventory listing keeps its distinct missing-App-source error policy (ADR 0129).
  Status retains installed managed Sys rows even without pending updates and labels current
  state as receipt-based, never a live check; missing sources stay explicit. App summary generator
  unknown/trust/failure counts must not be described as user modifications. Table padding uses
  terminal display width, with one shared label width across the visible managed Sys result rows.
  Generator summary units remain categories by default and files with `--diff`. Shell recovery's
  legacy `rolled_back_actions` report also counts cleanup after commit; CLI wording must not claim
  that committed content was rolled back.
  Receipt-owned App resources absent from active metadata remain visible even when their entire
  category is gone; they prevent the empty-installation message and retain uninstall-preview
  guidance without becoming upgrade candidates or changing files, receipts or exit status.
  App/Shell catalog list/info encode control-bearing names, descriptions and paths before styling or
  column measurement. Control-bearing targets get original-target guidance, never an
  escaped alias as a copyable operand; Core metadata, selection and inspection remain unchanged.
  The Shell catalog omits categories without commands for the active platform and shell. It shows
  only the first description line and flags Bun commands when Bun is missing from PATH.
  Shell detail views keep parsed paragraph and blank-line structure while encoding controls
  within each line. The available Shell detail view shows a source file only for an explicit
  command query. Footer hints use typed statuses, keep category or command scope, and direct
  launcher conflicts to inspection. Current commands alone need no action hint. Target lookup,
  ambiguity and missing-target exits retain their original policy.
  Installed App/Shell `info` encodes metadata labels/descriptions and path headings after inspection;
  verbose content keeps the existing lossy UTF-8 decoding and missing-final-newline behavior.
  Info diff file labels encode controls before unified-diff construction, so path newlines cannot
  become structural diff lines. Missing Shell script/snapshot notices also encode their paths.
  CLI migration, Info/update and broker policy diffs share LF-only line construction and explicit
  missing-final-LF markers; bare CR never splits or joins rendered change rows. Info/update display
  uniform CRLF on LF copies with both styles identified and explicitly report EOL-only changes.
  Mixed LF/CRLF retains individual terminators in the escaped diff. Raw content/status comparisons,
  hashes and installation bytes remain exact; Sys merge semantics stay separate.
  Local broker policy diff/update share stdout-aware diff encoding
  and colors; serialized comparison data, default-No confirmation and locked policy revalidation
  remain unchanged. SSH enrollment retains its separate local-TTY rendering and approval boundary.
  Its diff uses complete escaped lines, preserving structural LF and encoding CR; bounded summary
  labels must not truncate policy diffs or hide changed suffixes. Request-size limits remain intact.
  Shared source/overlay note values encode controls after source selection; internal label styling,
  column padding, literal backslashes and the saved physical paths stay independent of encoding.
- **Sys display encoding stays at the CLI boundary.** Suggested item operands use the shared
  positional encoder, including `--` for leading hyphens. Detection command displays distinguish
  program position from literal arguments and use POSIX/PowerShell encoding. Escape control
  characters in Sys labels before rendering or measuring columns, sharing the broker list rule.
  Catalog list/info also encode manifest/item descriptions before styling;
  metadata, receipts, process argv, approval and exit policies retain their original values.
  `sys info` also encodes recorded status detail, without treating a recorded failure as query failure.
- **Identifiers and diagnostics do not determine execution intent.** App code boundaries come
  from actual generator/hook/artifact assessment, never static resource-name prefixes. Optional
  `PlanStepV1.kind` binds relocation, stale pruning, forced removal and shared Shell delivery
  intent into the full Plan fingerprint. Executors use typed intent plus exact ownership/state
  checks; diagnostic codes remain review output, not deletion authority (ADR 0104).
- **Static validation retains its read-only order.** Source capture requires only filesystem
  observation. Declaration diagnostics precede App destination checks and ordered all-platform
  metadata validation; the first platform error wins. File filtering, snapshot executable flags,
  portable foreign-platform paths and V1 report ordering remain unchanged across module splits
  (ADR 0126).
- **Static validation codes follow typed error origins.** Missing references, duplicate targets
  or commands and Bun policy failures carry structured kinds at the failing check. Category
  names and human-readable error chains cannot change the code; unclassified metadata failures
  use `invalid_metadata`.
- **Authoring text encoding does not redefine report values.** Validation, lint and hypothetical
  Plan text escape controls in source paths, logical identifiers, diagnostics and permission labels
  with the shared CLI encoder. JSON, source identity, hypothetical planning and exit policies stay
  unchanged. Lint omits copyable commands for control-bearing paths instead of suggesting an escaped
  spelling as a different filesystem operand.

- **Path presentation never changes permission identity.** Planners and App/Shell/Sys action
  executors use one root-aware encoder, preserving Unix roots, Windows drive roots and UNC
  prefixes. CLI path labels are applied only after exact permission/provenance matching and never
  fed back into approval. External-code confirmation wording comes from typed code boundaries;
  plans without external/overlay code still require normal snapshot-bound approval.

- **Lifecycle display encoding follows identity matching.** Security Plan permission groups,
  backup associations, step classification, code boundaries and fingerprints use original values.
  Compact/detailed/bootstrap text encodes controls only at rendering. App result paths, labels,
  error chains, refresh notices and restart hints use the same encoder before styling, preserving
  stream choice and original error-chain depth. Control-bearing artifact and stale-source hints
  request the original category argument rather than constructing an escaped operand. Bootstrap
  preview encoding never changes injected proxy values; Git notices never rewrite process paths
  or captured Git output.

- **App install file failures remain visible at the CLI boundary.** Render all file results and
  hints before returning the typed already-reported failure for any `AppFileAction::Failed`.
  The footer counts failed files and says `Install incomplete`, including partial success.
  Hook failures retain their non-fatal policy; do not infer file failure from all lifecycle
  failures. Preview installs have their own count rather than being called skipped. This changes
  neither Core execution, approval, receipt persistence nor recovery.

- **App strategy changes preserve the installed ownership boundary.** At the same destination,
  whole-file copy may replace a merged JSON object only when every remaining key belongs to the
  installed receipt. Switching to copy lists the retired personal choices and whole-file uninstall effect;
  retiring saved choices requires human confirmation. A missing personal-only file stays absent until
  the reviewed strategy has keys to install, including after relocation. Moving only personal choices
  updates the receipt without rewriting either path or requiring template inputs. If the old
  location also has managed keys, remove those keys and preserve its personal content. The new
  location still needs no template inputs or file. Inspection resolves occupied personal keys before rendering a static template. Relocation diffs use the old receipt at the source and the reviewed keys at the new location. A copy receipt with a backup must restore
  it before switching to JSON merge.
  Expanding the managed set claims absent keys or keys explicitly adopted in the approved Plan.
  Record declined occupied keys in the same receipt, exclude them from subset hashes and removal,
  and retain their personal status even if their value changes or disappears. Key order has no ownership meaning,
  including in older receipts and journals. Initial adoption of matching JSON keys writes a receipt.
  A strategy change needs a receipt update even when the desired bytes already match. Refresh
  compares installed bytes using the recorded strategy. Refresh and artifact apply/remove check
  both App operation journals again under the lifecycle lock before running code.

- **Protected uninstall is incomplete in the CLI.** App and Shell report preserved/conflicting
  resources and failures explicitly, including partial completion, and actual commands return
  nonzero. A successfully generated dry-run remains zero and never describes its effects as
  executed. This policy uses typed lifecycle outcomes; Core ownership and approval stay unchanged.
  App force guidance uses the receipt strategy, while Shell conflicts never imply a force option.
  Compact uninstall may omit only known unchanged cache notices and empty permission sections;
  verbose review retains them and every Plan stays approval-bound. Only a typed already-reported
  CLI failure may suppress the binary's duplicate error; its exit remains nonzero and other
  errors/unknown diagnostics must remain visible.

- **Upgrade footers retain failure and preservation totals.** Aggregate upgrade includes managed
  Sys preservation/conflicts alongside App and Env preservation. Both aggregate and targeted
  footers show `Upgrade incomplete` and the authoritative report failure count before returning
  their existing errors. Hook warnings do not become fatal; approval, execution and Core reports
  remain unchanged. Schema output write errors propagate through the ordinary nonzero error path,
  rather than panicking or becoming success.

- **Review layouts remain pure and conservative.** Compact, detailed and bootstrap projections
  preserve classification and scope attribution when summarizing display. Unknown/blocking diagnostics, code
  boundaries, administrator access and uncomputable permissions remain visible. Incomplete or
  ambiguous bootstrap attribution falls back to the full review; display never edits the Plan or
  creates approval (ADR 0126). Bootstrap table rows retain order and explicit non-execution actions;
  grouped code cannot imply a target, execution timing or trust state absent from the Plan (ADR 0171).

- **Frontend approval is a consumed local capability.** Trusted human review retains the exact
  request and opaque configuration revision. Execution consumes a non-cloneable, non-serializable
  handoff and regenerates the Plan before delegating to approved Core methods. Read-only adapters
  receive neither runtime nor approval access; their error values contain only safe diagnostics,
  never raw error chains. CLI adapters render local details but cannot independently match approval
  or reconstruct an execution request (ADR 0080).

- **Frontend operation state never replaces recovery assessment.** Journal progress is durable
  bookkeeping and may lag an OS effect; it does not prove a live worker exists. The domain builds
  its summary and recovery Plan from one captured journal, and only the existing fingerprint,
  receipt and positive-marker checks determine recovery readiness. Corrupt/future journals are
  preserved. Stable events explicitly omit raw runtime codes, details, labels and process output;
  target fields must belong to the generated Plan's canonical allow-list. Neither serialized
  operation state nor progress events authorize mutation (ADR 0079).

- **Sys profile approval binds preserved integrations.** Profile enable/disable observes the
  resulting enabled item set; nonempty bootstrap observes the existing enabled set it preserves,
  in addition to selected receipts. Pure PATH integrations can change composition without changing
  permissions or code boundaries, so those indirect observations cannot replace this binding.
  An approved empty bootstrap ID list remains empty after approval revalidation; it must never
  enter implicit default-profile selection or perform installer/profile/receipt writes.

- **Shared SHA-256 encoding does not unify fingerprint protocols.** `digest.rs` hashes exact bytes
  and encodes 32-byte digests as 64 lowercase hexadecimal characters. Each caller owns its input
  order, framing, normalization, domain separator, prefix, version and validation. Plan/snapshot
  framing, workspace/cache protocols and FNV content receipt hashes remain distinct (ADR 0142).

- **A security Plan is not dry-run and approval is snapshot-bound.** `PlanV1` contains only ordered
  semantic steps, safe diagnostic codes, resolved permissions, and digests of exact source/state
  observations. App, Shell, managed Sys, Sys bootstrap, App refresh/artifact, and Sys profile
  planners accept only observation host traits; they cannot write/remove, execute
  generator/hook/artifact/bootstrap/profile code, request privilege, or apply
  split-DNS state. Plans cannot carry content, env values, secret plaintext, raw argv, raw errors,
  or private source paths. Every supported App, Shell, managed Sys, Sys bootstrap, App
  refresh/artifact, and Sys profile mutation must enter through an approved Core method that
  regenerates the Plan from fresh captured inputs and matches both its
  fingerprint and exact required permission set before the first mutation; missing or uncomputable
  permissions fail closed. Every execution adapter must pass Core the reviewed request, including
  populated plain/secret input identities; reusing a pre-review request with default input versions
  makes the final regeneration a different or blocked Plan. CLI `--yes` skips only the default-No
  prompt. Dry-run remains a separate
  preview contract. Specialized operations use `sys-bootstrap`, `app-refresh`,
  `app-artifact-apply/remove`, and `sys-profile-enable/disable`; they must not be described as
  lifecycle Plans or `LifecycleResultV1` operations.
- **CLI upgrade handoffs preserve domain and approval ownership.** Reviewed request/approval pairs
  stay private to lifecycle planning. Aggregate upgrade validates exactly one Shell, App and managed
  Sys Upgrade request in the established order before any runtime preparation; every preparation
  succeeds before any domain executes. Prepared handoffs are consumed, not cloned or reconstructed
  by adapters. These internal types do not authorize mutation: existing Core locks, fresh Plan and
  exact permission checks still run at apply time (ADR 0123).
- **Target upgrade summaries retain domain-specific units.** App counts changed categories and
  preserved non-auxiliary resources; Shell counts changed non-cache-only categories plus PATH and
  lifecycle conflicts; Sys counts changed resources plus preserved/conflicting resources. Fatal App
  and Sys totals come from their reports, so non-fatal hook outcomes do not change exit status.
  Aggregate upgrade retains its separate counters and App-before-Sys failure precedence. The named
  summary is display data, never approval or a shared transaction (ADR 0127).
- **Filesystem summaries are Core-attributed review data.** Optional `filesystem_review` groups
  bind exact permissions and their typed purpose/target into the Plan fingerprint. CLI summaries
  never infer ownership from path prefixes or suffixes, never remove required permissions, and
  leave user resources, ambiguous/unclassified effects, blockers and recovery paths explicit.
  `--verbose` restores exact permissions in displayed scopes; upgrade review omits entirely
  unchanged scopes by default, and `--verbose --full-plan` restores the complete review. Routine
  App/Shell cache writes share one internal maintenance summary in compact upgrade review;
  verbose review retains their details, and conflicts/unknown diagnostics stay explicit. Cache-only
  App permissions may move to maintenance only with unique Core maintenance provenance; known
  stale-source preservation notices then appear under Warnings. Ambiguous effects retain their
  original scope. The
  complete Plan always binds approval (ADRs 0094, 0097, 0099). No display mode creates directory-wide
  access.
- **Converged CLI upgrade is read-only.** Except for explicitly requested `--pull`, upgrade first
  loads config read-only and observes the same canonical target requests through Core. Only a ready
  Upgrade Plan with all `None` steps, no required permissions/code boundaries/analysis work, and no
  exceptional diagnostics can finish without approval or prepare/apply. A skipped manual-refresh
  notice alone is not work. Snapshot/cache transactions, preserve/block steps and unknown effects
  retain the normal path. This decision is independent of terminal/rendering mode and `--yes`.
  The fast path precedes config initialization, advisory workers and release-cache checks. Failed
  preflight observations never claim convergence; the original route retains its diagnostics and
  fresh review/approval/lock-time checks. It creates no approval or reusable reviewed handoff (ADR 0153).
- **No-op capabilities are decided by Core, never hidden by the renderer.** Current App files
  and current managed Sys items do not contribute operation permissions. Their observations and
  author statements remain bound; generators, hooks, shared transactions, and blocked Sys items
  retain independent requirements. Changes after review still invalidate approval.
- **Shell profile lifecycle permissions follow observed file changes.** A Shell Preset update alone
  does not imply a startup-file or managed-profile rewrite. Upgrade planning compares those files
  using the same read-only preparation as execution, binds the full source-command manifest and
  observed paths, and grants profile write/recovery permissions only for paths that can change.
  Re-planning must reject a different profile state before mutation (ADR 0096).
- **Bootstrap permission provenance is bound review data.** Target-local and shared permission
  scopes are captured before merging; their union must equal the aggregate required set. Scopes
  contain only safe capability identities/diagnostics and enter the Plan fingerprint. They do not
  create per-item approval or execution authority. Incomplete attribution must fall back to the
  full permission review rather than hide an unassigned capability (ADR 0086).
- **A Preset authoring plan is hypothetical and never authorizes mutation.** `shine preset plan`
  validates and plans from one immutable external snapshot, but observes only deterministic
  `InMemoryHost` state for the selected platform. The direct command uses empty state; declarative
  fixture tests may seed explicitly bounded observations. Its versioned report may reuse semantic
  step and permission-resolution values, but it must not serialize `PlanInputsV1`, a Plan fingerprint,
  `PlanApprovalV1`, private checkout paths, content, argv, environment values, secret plaintext, or
  raw errors. No apply entry point accepts an authoring report. `ready` means only that the
  hypothetical Plan has no blocker under the report's explicit absent-state assumptions.
- **Preset lint is policy over validated models, not a second schema.** `shine preset lint` loads the
  same immutable source scope and runs the existing all-platform validation before Core metadata
  lint rules. Invalid metadata is reported as a validation error and is never reparsed through an
  independent acceptance model. Lint reports contain logical targets/resources and stable codes;
  private-path findings never echo the suspected path. Warnings affect exit status only with the
  explicit `--deny-warnings` CI policy.
- **Preset fixtures are declarative assertions, never executable setup.** `shine preset test`
  accepts one category-local `shine.test.toml`, rejects unknown fields and unsupported schema
  versions, and runs each unique named case only through the synthetic authoring-report path.
  Seeded state and planning share a host-native synthetic root, independently of the simulated
  platform; receipt placeholders use TOML-safe paths under that same root.
  Host state may contain environment-name presence, opaque secret versions, bounded synthetic
  files, command-presence identities, current-version receipt documents, exact derived trust grants,
  and administrator state. Values and receipt contents never enter reports. Expectations compare
  structured validity, readiness, Plan kinds, actions, permissions, and stable diagnostic codes.
  The schema has no process invocation, setup, teardown, network, or arbitrary host-mutation field.
- **Preset schema reference is generated, not copied.** `shine preset schema` serializes JSON Schema
  from the Rust types shipped for authoring reports, fixtures, and bundle manifests, and captures
  command help from the live Clap tree. It must route before configuration loading. It does not
  redefine the App/Shell/Sys TOML grammar; runtime parsers plus `preset validate` remain authoritative.
- **Preset source migration is reviewed, metadata-only, and backup-first.** `shine preset migrate`
  derives candidates from one immutable effective snapshot, preserves unchanged TOML formatting,
  uniform LF/CRLF style and final-newline presence on rewritten metadata, validates candidates
  authoritatively, renders diffs through a CLI-only side channel, and recaptures both layers
  immediately before backup and apply. An explicit category or manifest limits all three captures to
  that category while retaining repository-relative file identities. The edited categories must retain the same members, origins,
  executable flags and bytes, including shadowed files. Its versioned report contains only logical
  targets, source layers, actions, stable codes, schema versions, hashes, and summary counts—never
  file content, diffs, private values, or physical checkout paths. Mixed LF/CRLF blocks rewrites
  until the author chooses a style. Dry-run creates no directory or file. Apply requires default-No
  review (or explicit `--yes`) and a complete owner-only backup set
  with hash/mode manifest before the first atomic metadata replacement or removal. Payloads, scripts,
  environment values, runtime manifests, and trust grants are never migrated. Opaque-code
  permissions, broad network access, and Sys v1 dispatchers are never inferred. Managed Git overlays
  are diagnostic-only; their retained diffs are explicitly upstream-only previews, excluded from
  automatic changes, with commit/push-before-pull guidance. A source change, backup/write failure,
  refusal, or remaining blocker fails the command even when independent safe edits have converged.
  Terminal summaries encode data before wrapping; diff headers encode logical paths before diff
  construction and body rendering preserves
  structural newlines while encoding CR/TAB/ESC. Migration displays paired CRLF as LF on
  presentation copies with a notice; bare CR/TAB/ESC remain encoded. Migration and info share
  stdout-aware diff colors after encoding, retaining existing forced-color overrides as well as
  `NO_COLOR` and ordinary redirection detection. Display escapes and colors never enter candidates or JSON.
  Control-bearing remediation targets require original operands rather than escaped command aliases.
- **Preset bundle bytes exclude host identity and author-only state.** `shine preset pack` uses one
  validation-clean immutable category snapshot and exclusion records from the same traversal. Logical
  file order, normalized mode, zero uid/gid/mtime, and a fixed gzip header determine bytes; physical
  checkout roots and enumeration order do not. `shine.test.toml` is excluded. `node_modules`,
  symlinks, private key candidates, private HOME paths, and executable files not referenced by a
  typed path-bearing metadata field block packing with stable codes that never echo suspected
  content or paths. Descriptions, labels, arguments, and other incidental strings never declare an
  executable payload. Without `--force`, publication must atomically reject any existing output
  entry, including one created by a concurrent writer; an existence check before replacement is
  insufficient. Force keeps atomic replacement semantics. Existing output ancestors must resolve
  to directories before processing `..`; regular files and links to files cannot be traversed.
  Text target rows escape controls at rendering; JSON targets and archive bytes retain their identity.
- **Preset snapshot identity excludes checkout location but includes the trust layer.** The v1
  digest binds sorted effective logical paths, exact bytes, captured executable intent, and each
  file's embedded, external, or overlay origin. Runtime, authoring and export walks reserve every ASCII case spelling of the `.git`
  component, including worktree pointer files. Capturing a filesystem layer must reject two native
  names with the same logical key and retain the native path as each file's origin. An overlay can
  shadow a base entry. The embedded distribution excludes Finder's `.DS_Store` at every depth.
  It must not include physical source roots: relocating unchanged source is not a
  semantic change, while changing an effective layer is. State observations use the same framed
  SHA-256 contract. Labels use canonical targets and logical resources; request flags, relevant
  manifests/receipts, live fingerprints, platform/mode, and outcome-affecting input identities are
  all bound. Plain environment values contribute only a hash, while secrets require opaque handles
  or versions and never contribute plaintext.
- **A Preset capability statement is not a grant or sandbox.** App categories, Shell commands, and
  Sys items may declare versioned command, filesystem, network, and system identities for review.
  They are optional, unverified author statements and never restrict arbitrary code. Missing or
  empty statements do not block trust enrollment. Supported App code with statically identified
  undeclared effects does block admission under ADR 0150. Explicit statements remain validated,
  enter the Plan fingerprint, and are not trust identity. Environment declarations and Administrator
  authorization retain executor semantics: required managed injection or elevation without the
  corresponding declaration remains fail-closed. No declaration creates external-code trust or
  bypasses ownership checks or Plan approval.
  Snapshot grants bind the complete effective category snapshot, including sorted logical paths,
  bytes, executable intent, and source layers. An explicitly requested development grant may accept content changes
  only while target, capability, physical source-root identity, and source
  layer still match; Preset content cannot create that grant. Trust grant schemas older than v2 are
  inspection/revocation state only and require a new review before execution.
  Untargeted upgrade includes declarations only from installed App categories, installed Shell
  commands, and recorded managed Sys items; merely available embedded, external, or overlay Presets
  cannot contribute required permissions or trust blockers. A fully current Shell
  command contributes no command-local mutation permissions; shared cache, snapshot, rendered, or
  profile actions contribute only their own exact transaction permissions.
  Filesystem declarations use logical bases and never embed a physical Preset
  checkout path; command entries contain no argv and environment entries contain names and
  sensitivity only. Pure planners merge explicit declarations with Core-bounded typed metadata and
  receipt ownership. An uncomputable structured requirement still blocks protected mutation; it is
  never converted into a broad implicit grant. Schema-v2 `opaque_code = "unrestricted"` is an
  optional author statement and cannot enable, suppress, or narrow Core's code classification.
  Shell/Sys permission defaults still resolve per target before planning.

- **Unisolated code classification is Core-owned.** Triggered App hooks, generators and artifacts;
  installed or sourced Shell commands; Sys scripts; and executable profile integrations are marked
  unisolated from typed entry semantics regardless of permission-table presence. Plans separate
  derived operation capabilities, author statements, and code-boundary/trust records. Built-in code
  uses distribution provenance. Default CLI review shows source, timing and trust without generic
  execution disclaimers or the opaque unrestricted marker; detailed review retains the complete
  permission and author statements (ADR 0159). Ordinary built-in Shell installation may use the
  task summary in ADR 0160 only when typed effects are fully accounted for. Plain environment
  requirements remain visible by name; secret requirements and other exceptions retain
  expanded review. Rendering never changes the Plan or approval.
  External Shell live
  deployment requires development trust; snapshot trust permits only snapshot delivery. A shared
  category snapshot replacement includes every installed dependent command as a selected or
  shared-resource-affected code boundary, and each affected external target needs one-time human consent or matching trust before
  mutation. Fully unchanged resources preserve no-op behavior, and uninstall/recovery do not require
  trusting code merely to remove or restore owned resources (ADR 0091).

- **Opaque Preset code is described conservatively, never sampled during planning.** A generator
  or lifecycle hook contributes known command/environment/administrator requirements plus an
  `execute` step and potential mutation step when its lifecycle trigger applies. Existing external-
  code gates may still block it. Every App script execution declares and binds its temporary category
  snapshot creation and removal under the Shine directory. If the original Preset disappeared, supported
  manifests/receipts may drive owned-resource removal, but missing teardown code is never
  reconstructed or executed.
  A generated App file still participates in first-install destination and fixed-backup observation;
  its Plan must declare the remove/write effects of moving an unowned destination, and execution
  must fail closed rather than replace an occupied `.shine.bak` path.
  User modification, occupied destinations, foreign launchers, and managed Sys ownership conflicts
  remain `preserve`/`blocked`; force must produce a distinct step or diagnostic and fingerprint.

- **App execution consumes captured bytes, never mutable source paths.** Generator, script hook,
  artifact and teardown entrypoints use a fresh private category copy per invocation. Relative helpers
  and the source/overlay path variables refer only to effective captured bytes.
  Without a captured overlay, explicitly inject an empty
  `SHINE_APP_OVERLAY_DIR` to override both inherited and caller-injected paths. Cleanup removes only
  that invocation's tree, including on spawn failure; persistent output uses the state/cache
  contract. Planners declare snapshot creation and removal. Unisolated code can still deliberately
  access other host paths; this is source consistency, not a sandbox (ADR 0092).
  External and overlay helper executable flags are captured with the bytes and restored in both
  execution copies. Never re-read source modes at execution time or copy ownership/setuid/setgid
  bits; executable intent also enters approval and snapshot-trust digests (ADR 0093).
- **Process limits apply while draining pipes.** Bounded reads retain at most the configured stdout
  and stderr limits, concurrently with stdin writes and child wait. Default capture treats overflow
  as failure; only Sys installers opt into tail capture, which discards oldest bytes and reports
  truncation without failing the process. Installer live output uses a bounded channel and bounded
  partial-line buffers; presentation never interprets child text as installation status, and child
  controls cannot overwrite CLI source tags. Installer rendering accepts only bounded, validated
  SGR color/intensity sequences, tracks stdout/stderr independently and resets styles before the
  next row. Installer text tabs become four spaces; literal backslash escapes remain unchanged
  and other text controls remain encoded. Live progress may redraw only its current row using
  CLI-authored controls, reserving the terminal's final column and keeping the complete source
  label visible. Normal logs, outcomes
  and error/cancellation cleanup commit pending rows. Terminal log rows explicitly return to
  column zero even when a child disables output processing; invisible partial fragments preserve
  a pending progress replacement. Redirected output is append-only; NO_COLOR
  suppresses styles without disabling single-line progress on a capable TTY. Detection and generators retain strict overflow failure.
  Timeout, I/O failure, or strict overflow kills and reaps the child; Unix bounded commands use an isolated process group so descendants are
  terminated too, including when the run Future is cancelled. A drop guard retains the group ID
  after the direct child exits; a failed or signalled child terminates the group before waiting for
  inherited output pipes to close. When inherited stdin is the foreground controlling terminal, execution
  lends it to the child group and restores the original group on success, error, timeout, or cancellation.
  Signal masks used for terminal handoff are thread-local and immediately restored.
  Optional Sys command-version probes have a 3-second timeout and explicitly detach from the
  controlling terminal on Unix via a new session, retaining process-group cleanup. Probe failure
  falls back to the executable path, never changes presence or triggers reinstallation.
  A post-capture length check is never a memory bound. Drop piped stdin immediately
  after writing to deliver EOF; Tokio's Unix `ChildStdin::shutdown` alone does not close the pipe.
- **Runtime file types and paths must remain valid across execution.** RealHost rejects FIFOs,
  sockets and devices rather than classifying them as regular files. CLI assembly makes runtime
  roots lexically absolute before capture/planning, so child cwd changes cannot reinterpret script
  paths or fixed App path variables. Ordinary source spelling and selected-root symlink policy
  remain distinct from lexical absolute resolution.

- **Proxy install preflights state before effects.** Parse the same regular-file configuration and
  manifest bytes that are captured for rollback, and check every launcher for ownership. Recheck
  each preimage before writing. A reported write failure restores touched files only while their
  content and mode match installation-owned states; preserve concurrent edits and report incomplete
  rollback. This does not provide crash recovery or expand lifecycle approval authority.

- **Root links and tree links have different policies.** A selected external/overlay root symlink
  resolves before capture and records its resolved source identity; broken root links fail closed.
  Ordinary directory origins keep their existing spelling for receipt/trust compatibility. Links
  inside a preset tree remain excluded.

- **App refresh requires exact receipt ownership.** Destination equality alone cannot select a
  generated file: the receipt source must match the requested category and logical source file.
  Both planning and execution enforce this even with force; a foreign receipt never authorizes
  generator execution or reassignment of its destination. Direct refresh orchestration retains the
  approved caller's lifecycle lock, selection-before-authorization, per-file continuation and one final receipt save before hooks. A failed final save does not roll back
  already-applied refresh writes; hooks do not run (ADR 0130).
- **App executable environment is explicit.** Generators receive only fixed `SHINE_APP_*` contract
  variables plus their `generator.env` mappings. Artifacts receive only the fixed contract plus
  their `[artifact].env` mappings. Shell and App runtime inputs declare `source`, optional `target`,
  and required `sensitivity` together; Core derives their effective environment permissions. They never inherit the full active `[env]` table. Plain values are
  fingerprinted by hash and secret values require opaque versions; neither value form is serialized
  into the Plan.

- **Host observation is explicit and domain execution receives captured inputs.** Filesystem and
  split-DNS observation ports are separate from mutation ports, which inherit them; planner type
  bounds remain observation-only. A shared runtime
  bootstrap discovers external/overlay directories and constructs snapshots through the selected
  filesystem host, so CLI, UI, tests, and future host adapters reuse one implementation. Runtime
  contexts carry home, Shine roots, platform, environment, and the resulting immutable snapshot;
  App/Shell/Sys domain logic never rediscovers them from ambient globals. Distribution-only
  embedded bytes enter from the frontend. Validation additionally receives captured cwd, manifest
  persistence always requires a filesystem host, and Sys inspection/preflight stays read-only;
  only authorized script execution materializes a private invocation below the Shine runtime
  root. Sys invocations never replace a running snapshot, retain captured helper executable intent,
  and clean only their own tree after success or error. Random invocation IDs are execution details,
  while creation/removal permissions remain bound to the category runtime root (ADR 0100).
  Core never reopens an external preset tree through `Path` helpers.
- **A host abstraction does not weaken ownership checks.** Real and in-memory managed-file paths
  share the same content hash, backup suffix, receipt, user-modification preservation, and
  manifest-version gates. Adding a new host operation must retain those checks rather than treating
  a successful write primitive as ownership evidence.

- **Frontend contracts are explicit redacted projections.** `FrontendService` consumes one fully
  captured `CoreRuntime` and returns versioned reports containing canonical identities, typed safe
  states, and stable diagnostic codes. Reports never copy raw errors, private paths, content, argv,
  process output, environment values, or secret plaintext. `RuntimeEvent` and typed inspection
  paths remain non-serializable; future event or inspection contracts require a new explicit safe
  projection rather than adding `Serialize` to those internal types.
- **A review request is not human approval.** AI/MCP adapters may request a fresh Plan for review,
  but they cannot create or accept approval authority, expose mutation, or treat a model assertion
  as confirmation. Only a trusted human-facing CLI/UI may construct the one-shot
  `PlanApprovalV1` after affirmative review; apply still recaptures inputs, regenerates the exact
  Plan, and validates its fingerprint and permissions before mutation.

- **Reusable lifecycle results contain identities and codes, never payloads.** Structured outcomes
  may record canonical targets, logical resource names, status, effects, and stable diagnostic
  codes. They must not copy raw errors/logs, source or destination content, environment or secret
  values, subscription URLs, credentials, or absolute destination paths into a reusable result.
  Human CLI diagnostics remain subject to their domain-specific redaction rules.
- **Lifecycle presentation is a CLI-only side channel, never a result payload.** App, Shell, and
  managed Sys may emit home-relative paths, human diagnostics, hook notes, and section events to a
  replaceable reporter, but those events are not serializable and must never be copied into
  `LifecycleResultV1`. Confirmation and administrator authorization use the separate interaction
  port so reusable execution does not depend on dialoguer or terminal rendering.
  Captured App notes retain their declared stdout/stderr stream and use that stream's color
  support. Shell install dry-run remains a link-selection preview, not a reviewed Plan; its text
  must not imply that conflicts, replacement effects, trust, permissions or profile changes passed
  assessment. Presentation changes retain the existing requests, approval and exit policies.
- **Lifecycle status distinguishes observation from execution.** Read-only `update` uses
  `dry_run = false` and `Pending`; explicit dry-run uses `dry_run = true` and `Previewed`.
  `Changed` means this execution changed Shine-owned state. App hooks/teardown may record execution
  effects without changing their established non-fatal exit semantics; managed Sys user
  modification remains a typed preservation conflict while the CLI keeps its existing failure exit.
- **App update presentation and reusable results share one Core assessment pass.** `AppRow` and
  `LifecycleOutcomeV1` must derive from the same per-file assessment; do not rebuild rows to obtain
  the structured result. Default read-oriented assessment never executes generators and reports
  `app_generator_not_evaluated` when dynamic desired content needs explicit execution.
  `--run-generators` is a separate opt-in assessment mode: it may execute selected generators once
  to derive in-memory desired content but must not write destinations/manifests or run hooks and
  artifacts. An evaluated `auto = false` change remains `app_manual_refresh_required`: presentation
  must exclude it from upgrade targets and point to the exact `app refresh` selector. A category
  with both automatic and manual changes must retain both actions. Typed inspection paths remain
  non-serializable and must not enter the lifecycle result.
- **Shell display fields never supply identity or status decisions.** CLI rows retain Core's file
  status, category, command name and ownership/missing-source flags. Pending matching, lifecycle
  targets, diff selection and uninstall guidance use explicit selectors; symbols and labels are
  presentation only. Category severity remains attention, partial, update, current, uninstalled,
  in descending order, with the last row winning ties. An otherwise-current category with an
  uninstalled sibling remains partial (ADR 0125).
- **Managed-file update details are field labels, not payloads.** The read-only comparison may
  report that destination or content changed, but must not copy the destination, desired bytes, or
  environment values into structured lifecycle outcomes. Ownership and user-modification checks
  still occur at apply/remove time against the receipt and live resource.
- **Every runtime manifest is a pre-mutation gate.** App, Shell, and Sys load their own manifest
  before destination/resource, embedded cache, snapshot/render, launcher, receipt, or profile
  mutation. Missing `schema_version` is legacy v0, read-only loads never rewrite it, the next
  successful mutation writes Shell v2 or App/Sys v1, and an unsupported future version fails first. The inner Sys
  receipt `version` is independent of `sys-manifest.toml`'s schema version.
  App and Sys readers share only their domain-owned in-memory schema normalization; each reader
  retains its original bytes, parsing diagnostics and IO behavior (ADR 0145).
- **Unix privilege routing uses effective UID.** Runtime assembly, administrator confirmation,
  privileged Host operations and self-install fallback share the native UID check. Windows
  drivers own their elevation prompts.
- **Bootstrap preparation precedes every installer and administrator prompt.** Validate persistent
  state, preflight all selected items, compose profile inputs and inspect startup files before running
  installers. A dry-run checks the Plan for the resolved selection. Keep fixed provider invocation
  and preview policy separate from Host execution; optional version probes belong only to
  execution-time detection. Stop after the first failed item without widening the selection, and
  retain existing successful-item profile/receipt persistence (ADR 0128).

- **Removal must use domain ownership checks.** CLI asset readers expose extraction, not lifecycle
  deletion. Approved Shell uninstall owns cache/launcher removal and receipt transitions; asset
  enumeration is not removal authority (ADR 0136).
  `launcher::unlink_managed_command_with_host` removes only symlinks pointing into the managed presets dir,
  plus **regular files that carry the native `# shine-managed`/`REM shine-managed` marker and a
  matching `# shine-target:`/`REM shine-target:` under the managed root** (Windows `.ps1`/`.cmd`
  shims and Unix `runtime = "bun"` launcher scripts); app
  uninstall is driven by `~/.shine/app-manifest.toml` entries only.
  Windows compares roots in the same native spelling as shim markers, removing only the verbatim
  prefix before component-wise containment. Non-Unicode paths fail closed; sibling directories
  and a foreign member of a shim pair remain conflicts.
- **Bun launchers are marked regular files, identified only by content, never by name.** A Unix
  `runtime = "bun"` command is a generated executable script (not a symlink); ownership and
  current-ness use production `launcher` Host probes and deterministic prepared resources, with
  the platform-native managed marker + target path under the managed root as ownership evidence.
  An unreadable/non-UTF-8/unmarked file is always `NotManaged` — treated as a user conflict, never overwritten or removed. `unix_bun_launcher_content` is byte-deterministic so a
  format change re-detects installed launchers as stale on upgrade; changing it is a format bump.
  Legacy content embeds the ordered `env` specs and Bun dependency policy. The `live-bun-v2`
  template reads those from its installed receipt; exact receipt comparisons still refresh both
  changes through an approved lifecycle operation. Ownership/removal still key only on the
  marker + target, independent of `env` and dependency mode.
  Pure templates live in `launcher/templates.rs`; grouping invocation fields must preserve exact
  bytes and the distinct creation/status name reconstruction rules. Neither grouping nor a single
  current resource permits replacing a foreign Windows companion (ADR 0128).
- **Shell preparation handoffs do not redefine receipt authority.** Named local transitions and
  removals retain ordered targets, previous/desired receipts and explicit absence before projecting
  the unchanged V1 contracts. Cache/render preparation retains preserved embedded bytes, optional
  modes, transform inference, shared-output conflict checks and original effect timing. Fresh
  observations, exact approval, transaction guards, receipt-positive commit and reverse recovery
  remain in their existing owners (ADR 0130).
- **Native CMD script escaping is receipt-versioned.** `native-cmd-v2` preserves apostrophes in
  a double-quoted PowerShell `-File` argument. Absent format fields retain exact legacy bytes for
  update, uninstall and recovery; PowerShell expression escaping must not be applied to CMD argv.
- **Backups use the `<name>.shine.bak` suffix** (`install_core/file_ops.rs::backup_path`).
  Uninstall restores from that exact name; changing the suffix orphans existing backups.
- **An app source has exactly one manifest destination.** A per-file `dest` overrides the category
  root, but changing that effective destination must relocate by manifest `source`: verify the old
  copy is unmodified and the new path is free, then replace the manifest entry. Never update the old
  path and separately install the new one; that leaves two owned copies for one source. Duplicate
  effective destinations within the active metadata fail before any install or upgrade writes.
- **`requires_admin` must persist on every manifest entry** (`install_core/manifest.rs::AppEntry`).
  Uninstall routes to the sudo removal path based on the stored flag, not by re-checking the
  path. Dropping it during (de)serialization silently breaks privileged uninstall (commit
  `70ee910`).
- **Privileged filesystem transactions must hold the host-provided cross-process admin lock** for
  their complete ownership-check, backup, mutation, and rollback sequence
  (`PrivilegedFileSystemHost::acquire_privileged_operation`, `$TMPDIR/shine-admin.lockfile`). Locking
  individual writes is insufficient because another process could race between backup and replace.
  Self-install uses the same host lock (commit `fbd9c55`).
- **App mutation serializes the entire manifest lifecycle per configuration directory.** Approved
  install, uninstall, upgrade, generator refresh, artifact execution, and recovery acquire the
  `FileSystemHost` operation lock before replanning and approval validation, retaining it through
  effects and receipt persistence. Unrelated receipt changes must survive; relevant changes while
  waiting invalidate approval. Acquire this lock before the privileged transaction lock (ADR 0105).
- **Shell and Sys mutation serialize before approval revalidation.** Each domain holds its own
  configuration-scoped lifecycle lock through manifest saves and transaction cleanup. Shell recovery,
  completion, live rendering and standalone receipt updates share the Shell lock; Sys bootstrap,
  profile changes, managed operations and recovery share the Sys lock. Internal helpers reuse the
  outer guard. Shell install, upgrade, uninstall, recovery and completion take the App lock before
  the Shell lock. They check profile writes against App and Sys receipts and pending file transactions.
  Shell cache transactions check both destination and rollback against App and Sys claims
  during planning, preparation and recovery. App and Sys reserve both entries of pending Shell
  profile and cache actions. App cache writes follow the reviewed per-file action. App cache
  cleanup skips overlapping categories based on receipts, recovery paths and overlays at
  review. Preview and execution keep that decision even after restoring backups and removing
  receipts. New App targets and their sibling backups cannot enter disposable caches.
  App files, secret files and managed Sys targets must stay outside the Shell output directory,
  including directory aliases. Shell validates rendered destinations and rollback siblings below
  the selected state root without consulting other domains ([ADR 0182](../decisions/0182-shell-output-directory.md)).
  Reserve Shine control files before creation and protect required directory ancestors
  ([ADR 0183](../decisions/0183-reserved-control-files.md)). App previews reject blocked
  file steps and use the reviewed-plan diagnostics. They can still report preserved steps and
  preview generator fallbacks without trusting or executing external code.
  Install and upgrade preflight reject file/ancestor collisions across App destinations,
  backups and rollback paths in either declaration order.
  For unselected App receipts, resolve a parent for hierarchy checks only when a file name
  matches a required directory name. Exact ownership checks compare matching normalized entry names.
  Recursive purge checks every name. Shell cache and profile checks lazily share App and Sys
  records within one Plan only. Lock-bound replanning, execution and recovery read fresh records.
  Journaled changes check their rollback paths. Install and uninstall bind the desired profile
  bytes, including source commands retained from other categories. Uninstall preview checks the
  same Plan readiness as apply. Completion checks the Shell journal before refreshing any file.
  Sys initialization, bootstrap, profile switches, managed execution and recovery take the App lock
  before the Sys lock, so another domain cannot claim a file between approval validation and receipt persistence
  ([ADR 0179](../decisions/0179-cross-domain-file-ownership.md)). Acquire lifecycle locks before
  privileged transaction locks (ADR 0106).
- **Lock timeouts never revoke a live owner's authority.** Operation locks use persistent regular
  files and OS exclusive locks. A 30-second timeout returns an error; neither timeout nor guard
  destruction unlinks the file. Process exit releases ownership through the OS (ADR 0105).
- **An approved App Preserve step must exclude the file before execution assessment.** This
  retains user-modified Copy/JSON content, backups, and receipts, and prevents its generator from
  running. Absence from the Action IR does not authorize a fallback write.
- **No code path should ask the user to manually type `sudo` on Unix.** Frontend interaction
  authorizes through `privilege::ensure_admin`; the real privileged host performs non-interactive
  mutations with the cached authorization. Self-install uses its CLI-only command adapter.
  Windows has no `sudo` equivalent, so its privileged paths still surface a manual
  "rerun elevated" hint instead.

## Declarative actions and recovery

- **Shell preparation pairs each Action with its execution payload.** One ordered in-memory step
  owns both; journal Action IR is a payload-free projection of that same sequence. Never rebuild
  correspondence with independently appended vectors or positional truncating iteration. Pairing
  does not replace Action validation, permission checks, journal-before-effect ordering, per-action
  progress saves or fresh recovery approval (ADR 0117).
  Within a profile step, each prepared file pairs its complete `ShellProfileFileV1` contract with
  private desired bytes. Project journal contracts from those records and apply the records
  directly; desired mode comes from the same contract identity. Bytes never enter the journal
  (ADR 0155).
  Cache removal has no private byte payload: its prepared marker carries no second file list.
  Apply iterates the validated Action contracts and rechecks each destination before moving it
  to rollback; receipt checks and recovery boundaries remain independent (ADR 0156).
  Cache replacement pairs each complete file contract with its private write bytes. Project the
  Action list from those records and derive previous presence and desired mode from the contract;
  preserve per-file patch ownership and rename/write/mode order (ADR 0157).
- **App factory preserves per-resource admission.** The observation-only factory validates
  approval before Host reads, then tries JSON relocation, Copy relocation, JSON merge and Copy in
  that order. Relocation requires its exact typed Update step; ordinary Create/Update matching keeps
  its existing target/resource/action rule. Generators remain excluded, non-admitted files emit no
  action, and upgrade stale-prune actions follow active-file actions. Desired bytes and construction
  locals remain local to that factory call and never replace fresh planning, executor authority or rollback checks
  (ADR 0121).
- **The executable Action IR is not the security Plan.** `PlanV1` remains a payload-free review and
  approval contract. `ActionIrV1` is created for execution only after planning and may carry resolved
  effect paths and content hashes, but never managed bytes, environment values, secret plaintext, or
  raw argv. Do not embed the Action IR in `PlanV1` or reinterpret semantic Plan steps as executable
  instructions.
- **Resource contract routing is exhaustive and fail-closed.** Action DTOs retain their schemas;
  private resource handlers must reject incompatible kinds or mark permissions uncomputable.
  App commit converts to an App-only borrowed view and explicitly dispatches every supported
  variant, including creation with no rollback cleanup. Journal removal follows every resource's
  receipt/live-state checks and successful cleanup (ADR 0116).
- **App upgrade completion owns the transaction guard.** Unjournaled, journaled-update and
  journaled-relocation states are private variants; only journaled relocation owns old-source
  cleanup. Keep the execution capability alive through immediate receipt save and commit, releasing
  it at the same per-file boundary. Receipt-save failure retains explicit recovery state (ADR 0128).
- **Shell phases share an exhaustive borrowed Action view.** Journal admission rejects non-Shell
  kinds before resource effects. Receipt-marker eligibility, commit preflight/cleanup and recovery
  projection/dispatch explicitly handle every supported Shell variant. Creation/update use matching
  launcher receipts without positive markers; other Shell variants retain their marker boundary.
  All commit preflights precede any rollback cleanup, and a cleanup failure retains the journal.
  Domain recovery handlers and fresh approval checks remain authoritative (ADR 0118).
- **Recovery is an explicit, freshly approved operation.** Ordinary planning, status, install,
  upgrade, and uninstall must not mutate an interrupted journal implicitly. `app-recovery` binds the
  exact journal bytes and current destination observation, validates its approval again under the
  host-provided cross-process operation lock, and only then mutates recovery state. The CLI exposes
  this only as `shine app recover [--yes]`; a ready Plan must show journal removal and require
  default-No approval, while blocked recovery preserves the journal. Background release gating must
  not make this recovery entry point unavailable.
- **A transaction-created file is rollback-owned only while unchanged.** The v1 App creation slice
  may remove a destination only when its bytes still match the Action IR's desired hash. Missing is
  safe journal cleanup; any other content is a blocking user modification and both destination and
  journal remain for explicit resolution.
- **A transaction-created App backup is restorable only while both regular-file paths match.**
  Backup-aware v1 creation binds the fixed `.shine.bak` path plus original and desired hashes, and
  starts only from an unowned regular file when that backup path is absent. Recovery may restore
  only from `(missing, original)` or `(desired, original)` destination/backup state;
  `(original, missing)` means mutation never started. Every other combination blocks and preserves
  destination, backup, and journal. The journal never stores either byte payload, a matching durable
  receipt commits ownership of both paths, and any non-matching receipt that claims the source or
  either path blocks recovery.
- **A managed App update moves, never serializes, its previous bytes.** The Phase 4 in-place update
  slice applies only to an unchanged receipt-owned static Copy at the same
  destination. Before replacement it journals, then renames the previous file to the canonical
  same-directory `<name>.shine.rollback` path; that path must be absent and unclaimed. The Action IR
  binds the previous App backup identity, prior mode and original/desired hashes but never either
  byte payload. Apply restores the prior mode on the replacement. Before the replacement receipt is
  durable, recovery restores only the exact original/missing, missing/original, or desired/original
  state; after it is durable, commit/recovery removes only unchanged rollback material. Any changed
  kind, bytes, mode-bound input, receipt, destination or rollback path blocks and preserves state.
- **An ordinary managed App removal commits through receipt absence.** The Phase 4 removal slice
  applies only to an unchanged, receipt-owned static Copy with no persistent backup and no force.
  It moves the destination to the canonical same-directory rollback path before
  removing the receipt. While the exact old receipt remains, recovery restores only an unchanged
  regular rollback file with the recorded mode and hash. After receipt removal, the journal must
  durably enter `receipt-committed` before commit/recovery removes unchanged rollback material; bare
  receipt absence cannot authorize cleanup and instead makes explicit recovery reconstruct the exact
  old receipt before restoring unchanged bytes. No conflicting manifest receipt may claim the action
  source, destination or rollback path. Any
  occupied destination, changed path, receipt conflict, backup, JSON merge or force
  case stays outside this action and must not inherit its rollback proof.
- **A backup-restoring App removal binds both file identities across two moves.** The applicable
  static Copy receipt must own the canonical `.shine.bak`, and the managed destination,
  persistent backup, and canonical `.shine.rollback` must be unchanged regular-file/missing states
  matching the Action IR's two modes and hashes. Before receipt commit, recovery accepts only exact
  managed/original/missing, missing/original/managed, or original/missing/managed
  destination/backup/rollback states; it reconstructs a missing exact old receipt before returning
  the user file to backup and managed rollback to destination. After `receipt-committed`, recovery
  keeps the exact restored user destination and removes only unchanged managed rollback material.
  Any changed kind, mode, hash, receipt, or claimed path blocks and preserves all three paths.
- **A forced App removal binds the modified file separately from its receipt.** The applicable
  Phase 4 action is limited to a receipt-owned static Copy regular file whose current
  hash differs from the receipt hash. The Plan must carry `AppForcedRemoval` intent plus the
  explicit user-modification override diagnostic.
  The journal stores both hashes and the current mode, but never file bytes, before moving the
  modified destination to canonical same-directory rollback material and optionally restoring the
  exact fixed backup. Before receipt commit, recovery reconstructs a missing old receipt and
  restores the exact modified destination plus optional backup; after `receipt-committed`, it keeps
  the completed uninstall state and removes only unchanged modified rollback material. Any changed
  kind, mode, hash, receipt, destination, backup, or rollback path blocks. Unchanged destinations
  use the ordinary removal action even under `--force`; non-static-Copy paths do not inherit this
  proof.
- **App upgrade stale pruning is receipt removal, not a generic upgrade write.** A stale static
  Copy or JSON entry may reuse the corresponding removal Action only when its current owned state
  still matches the receipt and the approved Upgrade Plan carries `AppStalePrune` intent for the
  exact target/resource. Planning must bind destination, optional persistent backup, canonical
  rollback material, manifest and journal effects with removal permissions even though the outer
  lifecycle operation is Upgrade. User-modified stale state is preserved, forced removal is not
  inferred. A missing destination permits receipt-only cleanup only when the receipt has no backup.
  Receipt absence still requires the positive journal commit marker before rollback material may
  be discarded.
- **App static Copy relocation is one receipt replacement, not create plus remove.** An approved
  `RelocateManagedFile` binds the exact old receipt, old destination, optional canonical persistent
  backup, old same-directory rollback, absent new destination, desired hash, and both privilege
  identities. The journal precedes staging the old managed file, restoring its backup, and writing
  the new file. Before the new receipt is durable, recovery removes only an unchanged new file and
  restores the exact old path/backup state; after it is durable, recovery preserves the final paths
  and removes only exact rollback material. The new receipt never inherits the old backup path. A
  missing old destination is eligible only without a persistent backup; JSON relocation does not
  inherit this whole-file proof. Static moves without an applicable relocation action block before mutation.
- **Generated App relocation still binds Core's known effects.** An upgrade Plan captures the old
  destination and exact canonical regular-file backup, declares removal/restoration and both
  privilege identities, and includes new-file rollback removal. Missing or unsupported backup
  state blocks. Opaque output does not waive those checks or grant static relocation's journal
  recovery proof. Execution obtains administrator authorization for a protected old location even
  when the new destination is unprivileged.
- **Privileged App static Copy changes the mutation port, not the rollback proof.** Create,
  backup-aware create, update, and the three removal actions persist `requires_admin`, derive
  Administrator permission, and require matching old/new receipts to carry the same flag. Planning
  requests elevation only for an actual protected path mutation. Apply, receipt commit, and recovery
  hold the host-provided cross-process administrator lock across revalidation and use privileged
  write/move/remove/mode operations for destination, persistent backup, and transaction rollback
  paths. A freshly reviewed recovery Plan requests Administrator only when its exact safe state
  changes one of those paths; receipt-only repair and journal cleanup do not. CLI recovery obtains
  authorization after Plan approval and before mutation.
- **App JSON merge owns the managed keys in its receipt.** Install/update and ordinary or
  forced removal bind the exact pre-operation JSON file as same-directory rollback material, but
  recovery reads it only to restore declared unique top-level keys into the current object. It must
  preserve every current unrelated value. Creation at an absent path removes the whole file only
  when no unrelated keys exist; after removal receipt commit, current JSON is user-owned and only
  unchanged rollback material may be removed. Invalid JSON, changed managed keys, changed rollback
  kind/hash/mode, or a receipt conflict blocks without mutation. Prior and desired JSON values never
  enter Action IR or the journal.
- **Managed JSON helpers preserve byte and subset identity.** The host-free `managed_json` module
  owns the existing pretty-object serialization with a trailing LF and FNV-1a subset hashing.
  A present `null` is not an absent key. No managed keys present yields no installed subset hash;
  a partial subset still yields its existing hash. Approval and recovery remain responsible for
  deciding whether an observed subset is admissible; helper extraction adds no write authority
  and never serializes JSON values into Plans or journals (ADR 0125).
- **App JSON relocation owns keys independently at both destinations.** `RelocateManagedJson`
  binds the exact old/new receipt identities, separate old/new managed-key sets and subset hashes,
  the optional old whole-file identity, canonical old rollback path, and an absent new destination.
  Before the new receipt is durable, recovery removes only the desired keys from the new object and
  restores only the previous keys into the old object, preserving unrelated current values on both
  sides. After receipt commit, the old object is user-owned; recovery preserves it, verifies the new
  managed subset, and removes only exact rollback material. Missing old state is supported without
  rollback. Invalid JSON, changed managed keys, rollback changes, occupied paths, or receipt
  conflicts block all recovery mutation. Neither prior nor desired JSON values enter Action IR or
  the journal.
- **The journal precedes mutation and outlives the receipt.** Write the versioned journal before the
  first action mutation, update action state atomically, persist the matching domain receipt, and
  only then commit by removing the journal. An existing or unsupported-version journal blocks a new
  operation; it is never overwritten, upgraded, or discarded best-effort. App journal commit must
  re-read and match the durable manifest receipt. If interruption happens after that receipt is
  durable, explicit recovery preserves the now manifest-owned resource and removes only the stale
  journal.
- **A first-time Shell launcher is rollback-owned only while every created resource is exact.**
  `CreateShellLauncher` applies only when the command has no receipt and all launcher paths are
  absent. One action covers a Unix symlink, a generated Unix Bun/live file, or both Windows shim
  files. `shell-operation-journal.toml` precedes the first path mutation and survives until the
  complete command receipt is durable. Explicit `shell-recovery` removes only exact
  target/hash/mode matches when that receipt is absent; any changed resource or conflicting receipt
  blocks, while an exact durable receipt preserves the launcher and authorizes stale-journal
  cleanup. Profile sentinel blocks, shared snapshots, launcher updates, and removals use separate
  proofs.
- **A receipt-owned Shell launcher update moves exact old resources before replacement.**
  `UpdateShellLauncher` applies only when the old command receipt is still exact, the current Unix
  launcher or every Windows shim matches the launcher deterministically reconstructed from that
  receipt, and each canonical same-directory `.shine.rollback` path is absent. The journal binds
  complete old/new receipts plus target/hash/mode identities, never launcher bytes. Each changed
  old resource moves to rollback before its replacement is written. While the old receipt remains,
  recovery restores only exact missing-or-replaced states; after the new receipt is durable,
  commit/recovery keeps exact replacements and removes only unchanged rollback material. Any
  changed resource, rollback path, or conflicting receipt blocks and preserves all paths. Foreign,
  already modified, removal, shared snapshot/render, and profile-block paths do not inherit this
  update proof.
- **A receipt-owned Shell launcher removal commits through a positive journal marker.**
  `RemoveShellLauncher` applies only when the exact old command receipt still exists, every Unix
  launcher or Windows shim resource deterministically reconstructed from it remains exact, and all
  canonical same-directory `.shine.rollback` paths are absent. The journal precedes moves of every
  launcher resource to rollback. After manifest receipt removal, the journal must durably record
  `receipt-committed` before commit or recovery may clean exact rollback material; bare receipt
  absence instead requires explicit recovery to reconstruct the complete old receipt before
  restoring exact resources. Any conflicting receipt, changed destination or rollback identity, or
  occupied rollback path blocks and preserves state. Foreign and modified launchers do not inherit
  this proof; shared snapshot/render state and profile sentinel blocks use separate actions.
- **Shell upgrade retains receipt ownership across source relocation.** Planning and execution's
  launcher filter both include the selected command's recorded source/rendered paths, even when
  current preset roots change. Empty snapshot receipt-transition sets remain invalid; unrelated
  launchers are never adopted merely because the operation is an upgrade.
- **An external Shell snapshot is category-owned, and receipt presence is not its commit marker.**
  `ReplaceShellSnapshot` applies only to approved snapshot-mode selections whose selected commands
  require no rendering. A current tree in this selection skips direct materialization even if
  its contents subsequently change. The action binds the whole sorted category tree, deterministic sibling stage and
  rollback directories, and all selected command receipt transitions. The journal precedes staging;
  the old tree remains exact rollback material until the selected receipts and a positive
  per-action commit marker are durable. Before that marker, recovery must evaluate launcher actions
  against the previous receipt set and restore the previous tree; afterward it may remove only the
  exact old rollback tree. Extra or changed stage files, changed destination/rollback trees, or
  conflicting receipts block all recovery. Embedded cache, rendered outputs, uninstall, and profile
  sentinel blocks do not inherit this proof.
- **Embedded Shell cache replacement is a category-scoped file-patch transaction.**
  `ReplaceShellCache` contains only files that the established extraction policy will write:
  missing files, plus differing files during upgrade or under `--replace-managed`. Every entry binds optional previous
  and required desired hash/mode identity with a distinct canonical same-directory rollback path;
  the action also binds all selected category command receipt transitions and a positive commit
  marker. Before the marker, recovery projects the previous receipt boundary and reverses exact
  created/moved/replaced files in reverse order; afterward it preserves exact desired files and
  removes only exact rollback. Non-file destinations, occupied or aliased rollback paths, changed
  files, or conflicting receipts block the whole action. Skipped existing and unrelated cache files
  are never transaction material. Cache removal, rendered/live output, snapshot removal, and
  profile sentinel blocks use separate proofs.
- **A lifecycle-rendered Shell file commits at a file and receipt-set boundary.**
  `ReplaceShellRenderedFile` binds the optional previous and required desired hash/mode identity,
  canonical same-directory `.shine.rollback`, every selected command receipt transition consuming
  that path, and a positive per-action commit marker. Before the marker, recovery projects those
  transitions back to the previous manifest boundary before restoring an exact prior file or
  removing an exact transaction-created file; afterward it preserves the exact desired file and
  cleans only exact rollback. Changed or non-file destinations, occupied/changed rollback paths, or
  conflicting receipts block all recovery. Embedded cache uses its separate file-patch action;
  rendered removal, execution-time live rendering, snapshot removal, and profile sentinel blocks
  do not inherit this proof.
- **Rendered Shell removal owns exact bytes only after the last consumer is selected.**
  `RemoveShellRenderedFile` binds the current regular-file hash/mode, canonical same-directory
  rollback, and every exact previous command receipt consuming that path. The journal precedes the
  move to rollback; receipt absence must be followed by a positive per-action commit marker before
  cleanup. Before the marker, recovery reconstructs missing previous receipts before restoring the
  exact file. Afterward it keeps the destination absent and removes only unchanged rollback. An
  unselected consumer, changed/non-file destination, occupied/changed rollback, or receipt conflict
  blocks or excludes the action. Unrelated rendered files are never category cleanup material.
  Invocation-time live rendering remains atomic rather than journaled, but it holds the same
  cross-process operation lock, refuses to run with a pending Shell journal, and re-reads its
  manifest receipt under that lock.
- **Shell cache and snapshot removal commit through their receipt set.** `RemoveShellCache` owns
  only exact receipt-owned cache files selected for removal; `RemoveShellSnapshot` owns the exact
  selected category tree. Both bind previous receipt transitions and positive commit evidence.
  Before the marker, recovery reconstructs missing receipts and restores only exact rollback
  material; afterward it preserves removal and cleans exact rollback. Unselected consumers,
  unrelated files, changed trees, and changed rollback material are preserved or block mutation.
- **Shell profile recovery preserves user bytes and loader order.**
  `ReconcileShellProfile` binds the previous and desired Shine-owned sentinel subset for every
  affected profile. When the destination still contains the exact forward output, restore the
  original bytes from verified rollback material. A later edit requires a sentinel-level merge.
  A detached block needs an identifiable insertion point before recovery can proceed.
  Before writing, record the destination in the journal so a failed cleanup can recognize the
  restored block and retain subsequent personal edits. A changed owned block blocks recovery.
  After all command receipts have been removed, full uninstall may remove remaining integration
  using the reserved `shell/profile` legacy boundary only. It cannot mix with command boundaries
  or create/replace a whole profile: execution and recovery both require an empty manifest, exact
  previous file/sentinel identities, canonical rollback paths and a reviewed profile step (ADR 0149).
- **Managed Sys recovery is receipt-positive and domain-scoped.**
  `sys-operation-journal.toml` precedes managed-file, split-DNS, or explicit profile-sentinel
  mutation and binds the exact previous and desired `SysRunEntry`. `shine sys recover [--yes]`
  regenerates its Plan under the operation lock. Before receipt commit it restores only exact
  prior file/DNS/sentinel state; after the desired receipt is durable it preserves desired state
  and removes exact rollback material. Only typed profile-block reconciliation may retain the
  same exact non-managed receipt: its positive journal commit marker, never receipt equality,
  decides rollback versus cleanup (ADR 0168). Committed profile cleanup permits missing rollback
  files but still verifies desired owned blocks and any remaining rollback material.
  Profile rollback retains the full staged file through restoration. A durable restoration marker
  permits retrying cleanup after one or more backups have been removed (ADR 0178).
  Managed-file recovery recognizes the complete path layout after each rename. An intact
  pre-operation layout needs no file writes, even when original and desired bytes match.
  After the commit marker the final destinations and persistent backup must match, whether
  or not cleanup already removed the rollback file.
  File-backed DNS resources share the managed-file destination, backup and rollback ownership checks.
  An interrupted DNS move may leave both exact rules present. Restore the previous rule before
  removing the new one. After receipt commit, cleanup requires the desired resolver layout.
  Apply, removal and recovery check those claims. Bulk apply selects installed managed items for the current OS.
  Apply preview and execution report malformed manifests. Removal uses the recorded resource
  and privilege even if its preset changes mode or loses inputs. A bootstrap or profile selection
  with the same OS and item ID requires the old managed installation to be uninstalled first.
  A change to the administrator requirement alone needs approval and updates only the receipt. A converged apply leaves it untouched.
  A conflicting receipt or changed resource blocks all recovery mutation. Core transaction entries acquire the privileged-operation lock exactly once;
  split-DNS host mutation primitives run beneath that boundary and must not reacquire it. Profile
  active/base/new/merge composition and bootstrap execution do not
  inherit this proof and must remain visibly non-transactional or opaque in their Plan.
- **Opaque execution is never granted declarative rollback by classification alone.** Hooks,
  generators, artifacts, shell bodies, scripts, and package providers retain explicit provenance,
  privilege, permission and unsupported-rollback classification until a narrower typed action
  replaces them. Keep `executable-preset-inventory.md` current when built-in executable capability
  changes.

## Shell profile editing

- **Independent Sys initialization never manufactures software state.** `sys-init` observes the
  complete run manifest, preserves the enabled set and reuses profile composition without
  detection or receipt writes. External base needs `sys/profile/<os>` authorization even when
  no item is enabled; every enabled integration retains its own check before publication.
  Explicit init can switch the account profile to the reviewed configuration. Recovery and
  implicit changes still check the recorded owner. Self-uninstall uses known program availability
  to decide whether to detach exact startup blocks (ADR 0184).
  Delivery remains non-transactional and cannot be recovered as a managed Sys action (ADR 0172).

- **Literal encoding does not select shell semantics.** Shared POSIX and PowerShell encoders retain
  exact output bytes. Callers still own Fish escaping, path normalization, `$HOME` expansion,
  SSH NUL rejection and nesting, and CMD literal/legacy reconstruction. An escaped PowerShell
  literal body excludes delimiters and must not become a CMD argument encoder (ADR 0141).

- **Declarative PATH integrations are literal and idempotent.** Repeated profile loading must not
  duplicate existing entries. Reuse each path expression's own quoting in membership patterns,
  including `$HOME` values containing whitespace, quotes or shell pattern characters.

- **Sentinel blocks are the only thing shine writes to user shell configs**
  (`# >>> shine >>>` … `# <<< shine <<<`, Core Shell profile handling; sys uses per-phase sentinels
  like `# >>> shine <os> sys pre >>>`). Only complete marker lines delimit an owned block.
  Personal commands and comments may quote markers. An incomplete or duplicate block blocks the edit.
  A current Shell loader identifies the configuration it sources. Completion and lifecycle refreshes
  preserve a different configuration's loader. Automatic legacy migration requires a complete generated inline body.
- **Preserve bytes outside owned blocks.** Shell consumes at most its preceding LF separator.
  Detaching Sys blocks preserves surrounding whitespace and the startup file itself, even when empty.
  The legacy hash reader retains its original marker extraction for older journals.
- **Line-ending differences must not register as changes on the sys path.** Preset templates are
  pinned LF (repo `.gitattributes`: `presets/** text eol=lf`), so the rust-embed'd template is
  byte-deterministic across build hosts. Core Sys reconciliation (`runtime/sys_profile/`) compares
  content line-ending-agnostically via `install::eol_eq`/`normalize_eol`: a pure CRLF↔LF difference
  (e.g. a Windows editor
  re-saving an installed loader file or profile) reports **no update** and leaves the user's file
  bytes untouched. Sys merges the composed snapshot with the normalized base and active bytes in memory.
  Genuine content changes still write LF. The two sentinel *removal* styles above are unchanged —
  only the comparison layer normalizes.
  The pure-Rust merge uses `similar::Algorithm::RawMyers` to retain pre-3.2 edit boundaries;
  display-oriented heuristics must not silently change ownership or conflict decisions.
- **Paths under `$HOME` are written as `$HOME/...`**, not absolute, for portability.
  Only that generated HOME prefix may expand. Literal path components must quote or escape dollar signs,
  backticks, quotes and backslashes according to the selected shell in generated Shell PATH, source and function snippets.
- **Shell sentinel recovery preserves current profile permissions.** Restoring the owned block
  retains unrelated user edits and current Unix mode; when the destination is absent, use the
  recorded previous mode. Atomic replacement stages existing private files with their mode before
  writing bytes, including when the original has already moved to rollback.
- **PowerShell profiles: preserve a leading BOM** when rewriting the file
  (`core/src/runtime/sys_profile/blocks.rs`, commit `81244f8`), and update **both** `Documents/PowerShell/` and
  `Documents/WindowsPowerShell/` profile files so pwsh and Windows PowerShell stay in sync.
- **Sys profile composition is activation-additive, not selection-replacing.** A targeted item or
  named selection profile enables successful item integrations but never disables previously
  enabled ones. Only `shine sys profile disable <ITEM>` removes that item's generated content.
  Shell-based list/selection filtering never replaces the complete manifest: composition and Plan
  binding retain unselected enabled integrations, rendering only those matching the target shell.
  Composition order is phase, explicit priority, manifest order, then integration order; failures
  must leave the last installed profile intact.

## Config files

- **JSONC transformation fixes its accepted syntax explicitly.** Preserve the existing comments,
  trailing/missing commas, loose keys, single quotes, hexadecimal and unary-plus numbers. Accept
  JSON5 leading/trailing decimal points, extended string escapes and line continuations, while
  keeping parser options explicit. Non-finite and overflowing numbers must fail rather than
  silently becoming `null`; decoded control characters must be escaped in the JSON output.

- **CLI configuration parser errors discard both source and value-bearing messages.** Minimal,
  full and layered TOML readers plus comment-preserving writers use one shared CLI error mapper.
  Workspace definitions, personal preferences, compiled cache documents, Broker policy and trust
  stores reuse it before their existing file context. Proxy captured-rule and manifest parsers also
  reuse it before mutation. The task registry retains its shared persistence reader, translating
  only TOML parse failures at the CLI boundary; its missing-file default and I/O chain stay intact.
  Keep existing file/field context, I/O errors, validation and write order; discard the original
  parser chain, since type errors can quote values even without source excerpts. Silent metadata
  probes remain silent, and serde's direct `Config` interface remains unchanged.
  Diagnostic paths and key labels encode terminal controls only at formatting; captured native paths,
  snapshot verification and original I/O causes remain intact.

- **Runtime migration syntax errors do not retain source values.** The recipient inspection,
  rewrite and final schema-state patch in `state migrate` share a file-only TOML parse diagnostic.
  Drop the original parser error, including its source excerpt, duplicate-key text and Debug chain.
  Preview and apply run the same in-memory recipient conversion for every target before cleanup or
  writes. A GPG key conflict, invalid recipient, or unsupported workspace version stops both modes.
  Both modes use Env's workspace selector. An explicit workspace replaces the discovered one.
  For a custom filename, validate the migrated definition in memory with Env's workspace reader
  before any cleanup or write, so an environment source cannot acquire a workspace version.
  Only targets with pending edits need recipient writes. Version updates retain TOML field comments.
  Migration action descriptions and current-schema recipient notices encode controls only at
  print sites, keeping the original paths in their apply closures.
  Workspace `env` and `env.encryption` must be table-like when present: scalar, array and
  array-of-tables inputs return ordinary redacted errors, never panics. Use optional lookups for
  absent settings. Migrate recipients in regular and inline tables alike, preserving the table form.

- **Self-install persists the path it actually writes.** Resolve `--dest` relative to the invocation
  cwd before installation and save the absolute path. Config-relative interpretation on reload must
  not redirect later upgrade synchronization to another binary.

- **Self uninstall removes program copies last.** Keep pending recovery evidence and persistent
  domain locks. Verify the self-install receipt, file identity and build digest before unlinking
  a program. Treat other installation channels as a manual handoff ([ADR 0165](../decisions/0165-self-uninstall.md)).

- **Trust store mutations serialize the entire read/modify/write cycle.** Grant and revoke acquire
  the persistent `trust.lock` OS lock before reading grants and retain it through private atomic
  persistence. Human review happens before locking; only the reviewed code identities are granted.
  CLI trust output escapes controls in targets, local source labels and author statements before
  styling or measuring columns. Control-bearing target hints omit copyable commands rather than
  turning a display escape into a different operand; matching and persisted identities stay raw.

- **Env precedence is unified and defaults never persist implicitly.** Builtin < overlay baseline <
  global config < global env file < project config < project env file. Keep raw definitions,
  effective values and separate description provenance; missing descriptions inherit, explicit empty
  descriptions suppress catalog fallback. Historical explicit entries remain untouched (ADR 0109).
- **Env writes select a layer, never follow effective sources.** Default scope is the active project,
  otherwise global. Implicit writes reject higher definitions even with equal values; explicit
  targets can maintain shadowed entries and must distinguish saved location from effectiveness.
  Delete requires a local entry, restores inheritance and never removes another key/layer. Old
  env `--force` rejects without writing; managed Git mirrors always reject env mutation.
- **Config writes serialize final snapshot validation and replacement per target.** Env writes,
  ordinary config saves, proxy config updates and recipient config migrations share the persistent
  `.<filename>.shine.lock` OS lock in the canonical target parent. Capture encryption inputs before
  invoking tools and reject changed inputs at commit. Never hold that lock over encryption or
  human input. This is not a multi-file transaction against external editors/Git. A failed post-save
  reload reports that saving already occurred. Reject symlink/special targets before opening.
- **Read-only env commands do not initialize runtime state.** List/get/explain share the runtime
  resolver but route before advisory work, overlay synchronization and mutable initialization.
  Explain hides all values unless revealed, never decrypts, and keeps paths out of safe DTOs.

- **Human-readable env output does not redefine values or write targets.** List cells escape
  controls only after redaction and use terminal display widths; get/export/injection retain raw
  values. Proxy toggles still select global config unless `--project` is explicit. Their post-save
  effective-state inspection is read-only and best-effort: inspection failure warns, but does not
  change the successful write's exit status. Self-upgrade failures preserve the error chain after
  the existing cache invalidation, without changing installation or recovery behavior.
  Proxy list fields encode stored command/with text without applying install-time validation.
  List/explain path headings, directed-write receipts and proxy-toggle paths also encode controls
  only at display. Proxy installation targets and post-save warnings, plus self-install sync results
  and warnings, also encode controls before styling without changing original errors or status.
  Missing-key/decrypt diagnostics encode only the displayed key; successful raw get/decrypt bytes
  and original key lookup remain unchanged.
  Explain's control-bearing encrypted-key hint requests the original key instead
  of offering a display-escaped alias. Raw get/export/injection and save/reload exits remain unchanged.

- **Shell result details are plain data, while statuses may carry styles.** Escape controls in
  `detail_line_text` before dim styling; do not encode status ANSI sequences. Activation hints use
  the shared CLI hint owner: control-bearing or non-UTF-8 paths request a new shell instead of
  proposing a display-escaped/lossy source command. Core profile paths and bytes remain unchanged;
  command-name summaries encode controls without changing stored names or execution. Structured
  link-conflict statuses and continuation rows encode data before styling. Control-bearing categories
  request the original category argument rather than offering an escaped alias as a repair command.

- **Configuration edits preserve comments and unrelated raw definitions.** Whole-table saves use
  `shine_core::sync_table`; directed env and runtime-schema edits patch `toml_edit` entries. Never
  replace a loaded file with a serialized effective struct.
- **Atomic file replacement never pre-deletes its destination.** Rename replaces existing files on
  Windows as well as Unix. Failure cleanup removes only the staged file; the previous configuration
  or receipt must survive a failed rename. `RealHost::write_atomic` uses the shared Core
  persistence implementation: stage with `create_new`, retain existing regular-file permissions,
  sync file bytes before replacement, and sync the containing directory on Unix or request
  write-through replacement on Windows. A sync failure after replacement is an operation failure,
  even when the new bytes are visible; callers must not discard recovery material on that error.
- **Configuration and env overrides are saved privately.** Global/project configuration and
  `shine.env.toml` writes use `atomic_write_private`: Unix temporary files start as `0600` before
  any content is written, and replacement cannot widen an existing private file's permissions.
  Env proxy rule install, toggle, and removal use the same private writer.
- **Windows proxy installs use names without executable suffixes.** Reject `.exe`, `.com`, `.bat`,
  `.cmd`, and `.ps1` case-insensitively before discovery or writes; never publish a POSIX script
  as a native executable. Legacy suffixed installations remain removable through uninstall.
- **Env proxy installation checks every launcher before writing any.** Windows extensionless,
  `.cmd`, and `.ps1` destinations all require absence or a regular Shine-owned proxy file.
  Foreign files, directories, and symlinks (including dangling links) remain untouched.
  Uninstall checks the complete launcher set before changing any launcher, rule, or receipt;
  ownership conflicts preserve all three. Install/uninstall share `proxy-lifecycle.lock`, acquired
  before the target configuration lock and all state reads, including project-scoped installs.
  Uninstall compares captured launcher bytes/modes again before mutation and each removal, preserving
  changed or newly appeared files. Installation rejects `shine` and `shine.exe`, ignoring
  case, because proxy launchers invoke Shine through PATH and would otherwise recurse.
- **Proxy launchers bind their installation's runtime directory.** All platform launchers pass
  an absolute `--config-dir`; a caller's environment cannot silently select another trust/env store.
  Text launchers require UTF-8 runtime and target paths; reject unrepresentable paths during
  preflight, never render a replacement-character alias into a runnable launcher.
  Project discovery still follows the caller cwd. Reinstallation upgrades legacy launchers.
- **Sudo home lookup uses the OS account database.** Use reentrant account lookup, including
  macOS Directory Services and Unix NSS, rather than parsing `/etc/passwd`. Copy account strings
  before dropping the lookup buffer; non-UTF-8 home paths must retain their bytes.
- **Project-only proxies remain transparent outside the project.** Missing active rules forward
  directly without environment injection. PATH discovery excludes the actual Shine bin directory,
  including directory aliases, while preserving executable names such as `cargo` for dispatch.
- **Proxy completion preserves child status and streams.** Enabled, disabled and unmatched rules
  share the environment runner's completion policy: success returns normally, numeric child exits
  propagate unchanged, and Unix signal termination maps to `128 + signal`. Forward stdout/stderr
  bytes unchanged; spawn failures remain contextual command errors. This adds no signal forwarding
  or process-group policy and changes no injection, lookup, launcher or persistence behavior.
- **Managed overlay synchronization uses the configured source.** Fetch from the current URL and
  explicit branch or remote HEAD before updating origin/resetting; failed fetches preserve the last
  checkout and origin even during relink. Before fetch and destructive synchronization, require a
  non-linked standalone checkout whose canonical worktree and Git metadata roots are exactly the
  managed directory and its `.git` directory. Repository-selecting environment variables cannot
  redirect Git operations. Git path output loses only its record terminator, never whitespace
  belonging to directory names. After a successful fetch/reset, clean untracked and ignored files and
  nested repositories only inside that verified disposable mirror, including when HEAD is unchanged.
  Initial clone rejects non-UTF-8 staging paths before Git invocation or stale-temp cleanup; it must
  never convert a native path lossily into a different writable sibling. Keep the existing UTF-8
  Git path-output boundary, native temp-path construction and valid-path cleanup/mirror policy.
- **Managed Git overlay configuration is global-only.** Project config does not load Git overlay
  keys, and all projects share `<shine_dir>/overlay`. Reject `overlay link --git` with an active
  project before saving or synchronizing; route through read-only config loading before runtime
  initialization or advisory work so refusal cannot initialize global state. Project-specific
  overlays use manual directory links. A project can read and pull the global Git overlay
  when it inherits it. A manual project overlay excludes that mirror from the pull.
- **Config discovery priority is fixed.** Without project config, `SHINE_CONFIG_DIR` >
  `SHINE_PRESETS` > `presets_dir` key > `~/.shine/` default. With project config, an explicit
  project `presets_dir` can override `SHINE_CONFIG_DIR`'s presets default; `SHINE_PRESETS` still
  wins. Source notices must respect that scope. Overlay info follows the effective manual
  directory before inherited Git settings; unlink messages do not promise embedded fallback.
  Source notices never reload config to predict post-save state or change source resolution.
  Code and [`data-flows.md`](data-flows.md#config-discovery) must agree.
- **Local Preset registration must not select lossy path aliases.** Both link modes reject
  unrepresentable native operands before `--create` and unrepresentable resolved directory paths
  before saving UTF-8 configuration. Expand with the captured config home. Shared full expansion
  rejects an unrepresentable home only when `~` or `$HOME` actually needs it; unrelated absolute
  and relative paths keep their existing behavior. Keep source modes, config locks and delta saves.
- **External app preset hooks and generators require scoped trust.** `post_upgrade`
  runs commands after upgrades, while an automatic file generator may run during an approved
  install/upgrade and supply effective source bytes. Embedded code may run implicitly, but external
  preset or overlay code requires one-operation human consent or a grant matching canonical target,
  capability, code digest and trust layer. Read-oriented checks execute it only through the explicit
  `--run-generators` mode; ordinary inspection remains process-free.
- **Script hooks belong to their parent lifecycle Plan.** A `post_install`/`post_upgrade` hook may
  resolve a native or Bun script from the immutable App snapshot and receive declared environment
  inputs plus the fixed `SHINE_APP_*` contract. Planning must bind its executable source, runtime,
  environment identities, temporary execution snapshot, and declared capabilities before App files
  mutate. It must execute only after that category changes. A hook must never recursively launch an
  artifact or another mutation with an independently approved Plan.
- **Bun package installation is source-scoped and explicit.** Embedded scripts and external scripts
  without a locked declaration run with `--no-install`. Only an effective external/overlay script
  whose own physical category contains both `package.json` and `bun.lock` may run with
  `--install=fallback`; one file without the other and any `trustedDependencies` field are errors.
  Overlay package metadata never changes an inherited embedded script. Shine never runs
  `bun install`, owns `node_modules`, or cleans Bun's global cache/virtual store, and dependency
  download never bypasses scoped trust. See ADR 0031 and ADR 0046.
- **External sys executable code requires target-local scoped trust.** Static detection/provider metadata and
  declarative PATH/env/aliases are safe to inspect, but external or overlay bootstrap/managed scripts,
  guarded eval/source, fragments, and base profile code require human lifecycle consent or a matching
  `sys/<item>` grant.
  `SysShellIntegration::has_executable_code` owns only eval/source/fragment classification for
  trust, planning, composition and pack. Each consumer retains its selection and authorization
  rules; classification never substitutes for a grant or fresh approval (ADR 0154).
  Read-only status paths must never execute sys code. Project config and Presets cannot authorize
  their own executable content.
- **Manual generators never run from implicit status or upgrade paths.**
  `generator.auto = false` leaves ordinary `list`/`info`/`update` local-only and causes upgrade to
  preserve the manifest snapshot. Install, `shine app refresh`, or explicit
  `info`/`update --run-generators` evaluation may run it. Evaluation never writes; refresh must
  target manifest-owned files and preserve user modifications unless `--force` is explicit.
- **Generator choice is bound to fresh approval.** An alternate generator is eligible only when
  the primary trigger is absent and the alternate trigger is present. Plan and execution select
  the same branch. Only the selected branch's inputs and code are used for execution, while
  preset lint checks both. A primary failure preserves last-known-good content.
- **Refresh shares rules, not captured authority.** Candidate selection and exact source/destination
  receipt admission use `app/refresh_selection.rs`. Planning selects candidates before loading the
  manifest; execution retains its manifest-first preparation order. Both use their own current
  manifest, and approved execution still locks before fresh Plan validation. Selection stays in
  declaration order and cannot authorize generators or reuse review-time receipts (ADR 0141).
- **Generator failures never destroy the last-known-good managed file.** Status
  and upgrade warn and retain an existing manifest-owned destination. An enabled
  generator with no successful installed snapshot fails rather than installing
  empty or partial output. Generator diagnostics must not include source URLs,
  credentials, or raw subscription records.
- **The Surge profile artifact treats `SURGE_PROFILE` as a user-owned file.**
  `profile-artifact.ts` rejects symlinks and invalid UTF-8, computes the full
  desired content before writing, replaces through a same-directory temporary
  file, and preserves mode and per-line endings. Include edits preserve quoted operands, untouched
  separators and trailing comments byte for byte. A missing patchable
  `#!include` is an error, never a successful no-op. Keep parsing and filesystem
  behavior shared by build and teardown; do not duplicate it in an overlay.
  Missing, unmatched, or nested legacy proxy-group markers fail before any write; an unterminated
  block must never turn the remaining user content into deletion material.
- **Surge General settings belong to a fixed native module.** `shine-general.sgmodule` is an
ordinary managed file with a fixed native Profiles destination and identity. Apply validates its
installed bytes against the reviewed snapshot before enabling; remove disables/reloads before
include cleanup and Core file deletion. Only that module is changed. Native command failures
fail explicit artifacts; retries observe native state rather than using a second ownership journal.
General values are never rewritten in the user Profile. Device-wide enable state, remembered
reinstall behavior and non-deduplicating `%APPEND%` are part of the documented contract (ADR 0166).
- **App persistent output uses state and cache directories.** Artifact Plans and execution create
  the per-category state/cache directories; the fixed App environment exposes those paths without
  an HTTP publishing directory. Legacy published files and native service registrations are not
  automatically removed. See ADR 0107.
- **Legacy HTTP service cleanup stays reachable after upgrades.** `shine clear serve` routes before
  configuration initialization and release checks; it only stops/removes the fixed legacy user
  service, preserves published files, and reports service-manager errors. Repeated cleanup is safe.
  Bare `clear` requires a target; `state migrate` keeps its versioned migration semantics.

## Personal tasks

- **Tasks and their completions use the same registry and schema.** Resolve the effective home and
  selected state directory without loading project or preset environment layers. A nonblank
  configuration directory retains its literal whitespace during discovery and runtime lookup.
  Resolve an explicit `--config-dir` against the caller's directory before exporting it so
  nested Shine commands keep the selected registry when a task changes working directory.
- **Task mutations lock before reading the whole manifest.** Save (including duplicate checks)
  and delete hold the persistent `tasks.lock` OS guard through atomic persistence. Reuse the
  bounded operation-lock port; never unlink the lock to resolve contention. Readers need no lock.
- **`shine task run` propagates the child exit code verbatim** and never runs the saved argv
  through a shell. Wrapping the failure in an anyhow error (or defaulting to exit 1) would corrupt
  the task's own exit semantics. Shell syntax is opt-in via an explicit saved `sh -c '...'`.
- **A missing task `cwd` means dynamic caller cwd.** Legacy `tasks.toml` entries have no `cwd`, so
  deserialization must default it to `None`; only an explicit `task save --cwd` fixes the working
  directory. Never reinterpret missing `cwd` as the save-time directory.
- **Task cwd resolution preserves filesystem identity.** Expand `~` and canonicalize using native
  paths, without lossy string conversion. Reject a non-UTF-8 canonical cwd before locking or saving
  the TOML registry, including force replacement; never select a replacement-character neighbor.
- **Task cwd display does not feed execution.** Save/info and the stderr run announcement encode
  terminal controls after home-relative formatting. Preserve stored native path identity, child
  stdout/stderr bytes, exit status and the existing lock, validation and direct-argv policy.
- **Task displays use the native platform shell.** Reuse program and argument encoders: POSIX on
  Unix, PowerShell invocation/quoting on Windows. Unix previews use external PATH lookup for
  zsh builtins and reserved words. An executable named `MODE=test` must stay a quoted program name
  because `env` would consume it as an assignment. Existing manifest names remain lookup identities;
  encode their controls only for status/error text and measure list columns by display width.
  Startup/cwd failure fields encode controls after raw path lookup and process construction;
  shell-quoted command previews remain independently copyable and never feed execution.

## Embedded presets

- **CLI asset source selection is instance-scoped.** `PresetAssetReader` borrows the selected
  overlay root from the consuming `Config`; enumeration and reads use that same root. Config
  loading must not register an overlay in process-global state. Pristine copy/bootstrap APIs
  remain embedded-only. Export finishes enumeration before writing to the destination. It retains the
  open overlay root for reads, uses each asset's enumerated source, and skips links below the root.
  When two spellings share a destination entry, the overlay wins over the embedded file on both
  first and forced export. Reject competing overlay files and file/directory name conflicts
  before publishing any preset bytes.
  Lifecycle execution uses Core's immutable snapshot;
  sharing bytes and the whole-tree digest is scoped to that capture. Fresh captures re-read the source
  ([ADR 0176](../decisions/0176-preset-snapshot-storage.md)).
- **Preset copy/export writes replace entries inside a resolved output root.** Reject nested
  symlinks, Windows junctions/reparse points, and special output entries before staging and
  publication. Set final permissions on a complete synced staging file before publishing it.
  Force replaces a regular file's entry without changing other hard-link names; non-force
  publication must atomically preserve any concurrent winner, not rely on an existence check.
- **`cli/build.rs` must keep `cargo:rerun-if-changed=presets`.** Without it, preset edits
  don't trigger re-embedding and the binary silently ships stale assets.
- **The generated built-in platform capability blocks must use runtime selector semantics.**
  The `builtin_presets` integration target checks capability docs using Core-derived App
  category and Shell command visibility from the pristine immutable snapshot for macOS, Linux, and Windows,
  then checks the delimited blocks in both public manual locales. Do not maintain a parallel
  platform map or weaken the test to trust prose labels; a preset metadata change and both generated
  blocks must land together. Regenerate them with
  `SHINE_UPDATE_PRESET_CAPABILITIES=1 cargo test --test builtin_presets --target-dir target built_in_preset_platform_capability_docs_are_current`.
- **Fallback depends on the selected preset mode.** In built-in mode, an overlay replaces matching
  paths and unmatched paths continue to read embedded assets. A full external preset source is
  authoritative for app and shell category discovery: a missing category or file is not silently
  borrowed from the binary. Sys v2 composes profiles from the selected snapshot's optional
  `profile/base.*` files and enabled item integrations; it does not fall back to legacy root
  `profile.pre.*` or `profile.post.*` templates. Existing installed profiles merge against their
  saved base and the newly composed content, independently of those legacy source files.

## External shell deployment

- **Shell command activation is command-scoped even though deployment is category-scoped.**
  External snapshots may materialize every source file in a category so commands can use sibling
  resources. Shell command selection applies both the declared OS platform and native source
  syntax: `.ps1` is PowerShell-only, while `.sh` is excluded from PowerShell. Embedded cache
  materialization keeps metadata and shared auxiliary files but excludes command sources inactive
  for that OS/shell combination; its Plan must authorize exactly that effective file set.
  Source-file presence alone never means that a command is installed.
  `shell-manifest.toml` entries and compatible legacy launchers are the activation receipts.
  Command-scoped install must upsert only its selected receipt; command-scoped uninstall must remove
  only its selected managed launcher/receipt and preserve installed siblings.
  A receiptless compatible legacy launcher uses its own exact-resource removal journal and positive
  commit marker; planning, execution, and recovery must share the same ownership probe and must not
  invent a historical receipt.
- **External source selection and installed state are separate.** Snapshot mode materializes
  effective shell categories below `<shine_dir>/installed/shell/`; launchers must never point at
  the user-owned external tree unless `external_shell_mode = "live"` is explicit.
- **Shell snapshot delivery retains captured executable intent.** Both transactional raw trees and
  transformed snapshots restore executable flags from immutable Preset inputs, never by reopening
  source modes. Inspection and planning share content-plus-executable comparison so mode-only
  changes and older broken snapshots require upgrade. New recovery tree identities bind the flag;
  old journals that omit it retain their original content-only comparison.
- **Live transforms are manifest-constrained.** Generated launchers may request only a canonical
  target recorded in `shell-manifest.toml`; the renderer writes only below `rendered_dir`, stores
  no env values in the manifest, uses atomic replacement, and fails rather than executing stale
  output after a transform error.
- **Single-process Live Bun launch is receipt-bound.** Schema-2 Shell receipts record
  `live-bun-v2` and an explicit installation root only for transformed, nonsourced Live Bun commands.
  Legacy receipts reconstruct the exact old templates. Format/root affect Plan and Action receipt
  identity, update, uninstall and recovery; old receipt readers reject new journal fields.
  Preparation validates one unique canonical record and its regular, bounded paths under the same
  operation lock, then renders once. CLI drops captured runtime inputs before declared env decryption
  and Bun wait, using one layered Config and no workspace or version lookup. Rendering and launch
  are not jointly transactional; output can change after lock release (ADR 0102).
- **External uninstall never deletes source.** It may remove Shine-owned snapshots, rendered
  files, manifest entries, and managed launchers, including legacy launchers pointing into the
  external tree. The external presets and overlay directories remain untouched.
- **Shell inspection cannot acquire execution capabilities.** `inspect_shells` and its snapshot
  comparison require only `FileSystemObservationHost`. Per-command observation preserves Host read
  and error order; the subsequent change/status projection has no Host access. Keep conflict ahead
  of uninstalled/trust/update/missing-rendered/live/current status, retain change order and clear
  changes for uninstalled commands. Receipt-only rows remain inspection data, not execution metadata.
- **Shell inspection and planning use the same launcher ownership probe.** Both recognize
  category-scoped managed roots, the active overlay, and recorded source/rendered paths, including
  the platform's complete launcher resource set. Receipt-only commands remain visible as missing
  Presets and are preserved by upgrade; source deletion never authorizes uninstall. A shared
  snapshot replacement that would discard a missing command's category state is blocked until
  the source is restored or the command is explicitly uninstalled (ADR 0081).
  Receipt-backed stale symlinks within Shine/preset roots retain upgrade repair; this does not
  widen ownership for regular launcher files or links outside those roots.
- **Shell update/upgrade must preserve foreign launchers.** Ownership is checked with the same
  managed-root proof used by uninstall. A regular launcher outside that proof is a structured
  `Conflict`, is not counted as a pending update, is excluded from forced launcher refresh, and
  retains its command receipt. Compatible legacy/stale symlinks keep their existing upgrade repair
  behavior.
- **Preset materialization excludes `node_modules/` at every depth.** External Shell snapshots and
  overlay copies retain `package.json` and `bun.lock`, but never copy a local installation tree into
  Shine-owned state or embedded extraction.

## Secrets

- **App secret plaintext is a distinct managed resource.** Metadata v3 references workspace
  file groups; ordinary generators, transforms, caches, diffs and persistent backups must never
  receive decrypted bytes. Require exact approved selection, equal-content-only adoption of
  unowned targets, private initial creation and HMAC-backed ownership. A missing fingerprint key,
  occupied rollback path, changed receipt or replacement must preserve evidence. Secret recovery
  is explicit through `app recover`; source/permission changes invalidate review. See ADR 0158.
  A missing durable applied identity blocks recovery that would delete a present created target.
  Different non-root owners require pre-existing searchable parents before decryption; do not
  automatically change parent ownership or permissions.
- **File broker authorization is separate from environment release.** Bind complete mappings,
  ciphertext versions, remote targets, operation and App snapshot/permissions in a local v2
  policy. Only a subset of its explicit release list may be requested. Preserve v4 frame/chunk
  limits, nonce checks, whole-response-before-write, cancellation and sensitive-buffer wiping.
  Neither session discovery nor fallback may authorize release after a broker rejection.

- **Owned workspace plaintext follows scope lifetime.** Compiled and explicit environment maps
  wipe values on replacement and drop; consuming iteration retains the guard for unconsumed
  entries. Dotenv serialization and decrypted cache buffers use zeroizing owners, including error
  and cancellation paths. Decrypted-payload parse errors must omit source snippets and parser
  chains that retain plaintext. Drop owned maps before child exit propagation, since `process::exit`
  bypasses destructors. Existing broker map APIs explicitly transfer successful result ownership.
  Shared source precedence must not skip validation/decryption of shadowed sources or reduce
  complete declared-secret sets bound to broker policy (ADR 0114).
  `workspace/source_payload.rs` shares sealed-source validation and full decrypted-key equality.
  Plain export bypasses decryption; local and broker callers retain their existing hint wording,
  precedence and release filtering. Sealing uses the pending-source decoder without the sealed
  precondition. Cache/broker snapshot metadata validation never decrypts (ADR 0141).

- **Workspace file groups are explicit binary release.** Version 3 mappings require repeatable
  `--file-group` selection. Capture all ciphertext before decryption and decrypt all selected files
  before target creation. Reject links, hard-link aliases, path/case overlaps and pre-existing run
  targets; workspace-definition overlap, mapping overlap and path locks use the same Unicode
  canonical-decomposition and case-folded path keys, including paths that do not exist yet.
  Git plaintext targets must be ignored and untracked in their own repository, including
  nested repositories. Compare the complete repository index using the same case/Unicode path
  keys, including deleted working files and aliases in parent directory names. Git discovery errors
  fail closed; exit 128 alone never proves absence. Confirm non-repository directories only with
  a recognized ordinary or mount-boundary absence diagnostic, empty stdout and no ancestor `.git`
  marker; mount-boundary detection must not hide broken repositories or other inspection errors.
  Run previews use stderr, preserving exact child stdout; dry-run previews use stdout.
  Preview paths are quoted with control characters escaped on one line. Seal/removal/export result
  paths and cleanup warnings encode controls only when rendered; child stdout remains raw.
  Display strings never
  replace the raw filesystem paths used for preflight, crypto, locks, writes or cleanup.
  Keep targets inside the workspace.
  Create plaintext privately before bytes are written (Unix 0600/0700, Windows protected current-user
  ACLs), hold shared path locks, and recheck captured inputs before writes/deletion. Cleanup uses
  open-handle file identities, retains replaced files, and runs before child exit propagation.
  After path-boundary checks pass, an absent target is already cleaned, including when the child
  removed its parent directory; absence must not change the child status or skip other mappings.
  A dangling replacement link is not absence. Permission and other inspection failures remain errors.
  Path identity inspection does not request plaintext read access; Unix child permission changes
  must not prevent removal of an unchanged owned file. Links, hard-link aliases and replacements
  remain protected. Binary age release retains required phone QR/opted-in interaction while
  keeping captured ordinary backend diagnostics hidden. Binary encryption pipe failures and output
  overflow terminate and reap the backend before returning.
  `--remove-plaintext` verifies every written ciphertext before any deletion. Dry-run reads only
  configuration/metadata, never plaintext or password tools. No build-driven resealing or file broker
  release is implicit. Interrupted preparation drops staging guards; scoped commands supervise
  descendants. Abrupt termination can leave targets, which subsequent runs must refuse (ADR 0110).

- **Dotenv import is private before writing pending plaintext.** Generated workspace and source
  files use private staging, including forced replacements and unmarked imported values. Without
  force, preflight checks directory entries (including dangling links), and final publication uses
  `atomic_write_private_new` so a concurrent writer cannot be overwritten. Force explicitly selects
  `atomic_write_private` replacement. This remains per-file publication, not a multi-file transaction.
- **Forced identity generation preserves the old identity until validation succeeds.** Generate
  into an absent path inside a same-directory private staging directory, restrict the file to 0600
  on Unix, extract its recipient, then use synced replacement. Never delete the old key before
  invoking keygen. Normal initialization retains keygen's exclusive-create semantics.
  Pass output/staging paths as native OS arguments for both ordinary and Touch ID keygen. A
  configuration hint must not substitute a lossy path: retain absolute TOML quoting for UTF-8
  paths and omit the copyable assignment for unrepresentable paths.
  Identity list and ordinary/Touch ID generation result rows encode display paths and recipients;
  native argv, source comments and copyable TOML hints (including multiline values) remain raw.
  Identity preflight/read errors, including public phone-stub reads, encode only display paths and
  invalid policy labels. Error chains retain typed I/O causes and never include identity contents.

- **Sealing replaces only regular source files.** Reject symbolic links before capturing any
  sources and recheck before replacement; on Unix require exactly one hard link. Atomic rename
  over a linked path must not report plaintext cleared while another alias still holds it.
- **GPG output belongs to the caller.** Encryption and decryption pass `--output -`, overriding
  local option-file destinations. Successful encryption with empty stdout is an error and must
  not replace a pending-plaintext source with an empty payload.
- **Encryption drains output while feeding plaintext.** GPG/age can write before reading all
  input, so stdin writing, stdout/stderr draining, and child waiting must proceed concurrently.
  I/O errors terminate and reap the child; encryption callers enable kill-on-drop for cancellation.
- **Age sealing never drops unavailable recipients.** Age 1.3 native `age1tag` recipients remove
  the Secure Enclave and phone plugin dependencies from encryption, but explicit `age1phone` and legacy plugin
  recipients still require their named recipient plugins. Missing plugins fail before old-payload
  decryption; Shine never seals to only the locally available subset. `state migrate` changes only
  configured Secure Enclave public recipient encoding, not identities or ciphertext (ADR 0008).
- **Direct secret decryption writes byte-exact plaintext to stdout.** `env secret decrypt` must not
  append a line ending or mix status presentation into successful output. Default non-QR phone
  decrypts also capture the age client's progress diagnostics; explicit QR and opted-in messages
  stay interactive, and captured diagnostics become visible when decryption fails. A shell may
  independently move its next prompt.
- **Shell export rejects unrepresentable values before output.** After selecting/decrypting the
  winning stored value, `env secret export` rejects NUL with an error that omits the value. Print no
  partial export code, do not fall back from a selected secret, and preserve raw get/decrypt output.
  The Unix `shine-env-export` and `shine-theme-sync` helpers evaluate only successful output
  and return the producer's failure code. Disabled automatic theme sync succeeds without exports.
  Keep its capture variable inside command substitution so an exported alias cannot be shadowed.
- **PowerShell exports survive native pipeline transport.** Windows PowerShell 5.1 splits native
  stdout into lines and decodes bytes using its console code page. Encode CR/LF or non-ASCII values
  as a single ASCII UTF-8 Base64 decoding expression, retaining ordinary ASCII literal quoting.
  Exercise the shipped PowerShell source helper under UTF-8 and a legacy code page, preserving
  Unicode, exact CR/LF bytes and the caller's encoding. Do not alter stored values or raw output.
- **A valid nonmatching plugin identity is an ordinary miss within the selected age backend.** The
  plugin must return no file key and no stanza error so reference age can try the next configured
  identity. Malformed supported stanzas, unavailable identity state, cancellation, and final
  backend failure remain terminal; hybrid never switches backends after such a failure.
- **Phone identity setup crosses only a public configuration handoff.** Shine may invoke the
  standalone plugin's transactional setup and record its versioned public stub path and recipient,
  but it must not allocate, discover, copy, remove, or repair plugin TPM/Secure Enclave keys, replay, locator, pairing,
  or recovery state. A failed Shine config write never authorizes cleanup. Phone setup does not
  change the default secret backend or add a phone-only recipient set. Receipt paths are display-escaped;
  stored identity paths and TOML recovery assignments preserve the original values (see
  [ADR 0075](../decisions/0075-phone-identity-setup-handoff.md)).
- **Decrypt routing is self-describing.** Untagged data is GPG, `age:` is age and
  `hybrid:` is the versioned two-wrapper envelope (ADR 0084). Encryption defaults never
  reinterpret stored ciphertext. Only hybrid consults the local decrypt
  preference (personal workspace override over global default for local handlers); failure or cancellation never switches backends. Parse and bound the
  envelope before any tool invocation, and authenticate both wrappers before release.
- **Hybrid sealing binds the complete workspace and source snapshots.** Resolve and
  preflight exact public recipients before old-payload decryption; both wrappers must
  succeed. Hold the single seal lock beside the workspace (beside the source for a standalone seal)
  from snapshot capture through private atomic replacement. Compare complete bytes immediately
  before rename. Noncooperating editor races
  in that final interval are outside the portable lock guarantee (ADR 0084).
- **Hybrid local caches follow the locally selected backend.** Validate captured source
  structure before cache decryption, and bind source/policy snapshots, backend and workspace
  recipients inside the encrypted cache. Never reuse legacy caches or global recipient fallbacks.
- **Environment cache hashes bind field boundaries.** Both ordinary and hybrid-local caches use
  versioned, length-prefixed snapshot fields with source counts, explicit file-presence tags and
  native path bytes. Moving content across path/source boundaries must invalidate the cache,
  even when the old concatenation would have been identical. Reject prior cache versions.
- **Hybrid unwrap diagnostics are bounded at the pipe.** Both tools pipe stderr with a 64 KiB
  limit and a 96-byte stdout limit; overflow terminates and reaps the child. Discard diagnostics
  by default. Only phone QR or explicitly enabled phone messages are forwarded live under that
  same limit; do not silently inherit stderr or switch backends on overflow.
- **Workspace project cache keys preserve native directory identity.** Hash the canonical native
  path encoding, including the fallback when canonicalization fails. UTF-8 project keys retain
  their existing bytes; lossy display aliases must never select another project's cache directory.
  Cache decryption failure/cancellation is terminal. Personal workspace preferences are trusted
  local input; broker requests cannot supply them (ADR 0085).
- **GPG ciphertext stays untagged.** Adding a tag to existing GPG secrets, or changing the `age:`
  prefix, breaks every secret encrypted before the change.
- **Persistent file export transfers ownership only after complete preparation and writes.**
  `workspace export --format files` selects explicit version 3 groups and mode, never env sources.
  Share seal/run locks, capture all ciphertext before decryption, decrypt everything before creating
  targets, and recheck workspace/source snapshots before and throughout writes. Final exclusive
  creation rejects concurrent destinations; existing targets are never adopted or overwritten.
  Private files are synced before completion; all existing file-group path/Git/size constraints apply.
  Keep the owned-object cleanup guard armed across writes and cancellation, and disarm it only after
  final input and output identity checks. Failure removes only newly owned files/empty directories,
  retains replacements, and reports cleanup errors. Success leaves user-managed plaintext that run
  must still reject. This is not a multi-file transaction or crash-recovery mechanism (ADR 0112).
- **Dotenv export decrypts only on explicit request.** `shine env workspace export --format dotenv` omits
  secret-winning keys unless `--include-secrets` is present, never mixes in the caller's process
  environment, and never prints exported values in its status or dry-run output. On Unix, an
  export containing secrets must be created privately (`0600`) before plaintext bytes are written;
  chmod after a wider temporary-file write is not sufficient. Without `--force`, publish through
  Core no-clobber finalization after preparing the complete temporary file, preserving concurrent
  winners and every existing destination entry, including dangling links. Only `--force` selects
  atomic replacement. Private staging applies equally to new publication and forced replacement.

## SSH transfer

- **Local status waits are bounded without changing error classification.** Connection/handshake
  and status request each have a five-second deadline, scoped only to `local status`.
  Connection errors remain stdout observations with success; post-handshake errors remain command
  failures on stderr. Transfer and broker approval waits retain their own policies. SCP preview
  quoting is presentation-only and never feeds argv or path resolution.
  Encode status session/host/directory fields, connection observations and rejection messages only
  at display sites. Dispatch session status before config loading and retain the raw socket/token
  data and protocol timeout/exit boundaries.

- **SSH diagnostics are encoded independently of transfer frames.** Connection-task errors and
  session cleanup warnings encode terminal controls only at printing. Protocol parsing, task
  tracking/draining, replacement-file preservation, cleanup best-effort policy and raw child Log
  frames remain unchanged.

- **SSH session resources are owned from the first setup step.** Listener binding, context
  persistence, spawn/wait failures and cancellation must release the listener and session
  directory. Stop and await the accept loop before draining connection tasks; finish cleanup
  before propagating the SSH exit status, including `process::exit` paths.
- **SSH construction preserves the user option boundary and wrapper bytes.** The named parsed
  result is local input data, not approval. Preserve separate/attached option values, repeated
  option order, `--`, destination and remote argv; POSIX quoting and encoded Windows wrappers stay
  byte-compatible. An explicit `-S`, `-o ControlPath` or `-o ControlMaster` keeps the user's
  reconnect options authoritative for transfers. Pure builders own no listener, process or broker
  capability. Session setup,
  broker mode/trust/nonce checks and cleanup remain at the original orchestration boundaries
  (ADR 0130).
- **IPv6 transfer destinations remain one address.** Bracket IPv6 literals, including user and
  zone-qualified forms, in SCP operands. Select SCP for literal IPv6 destinations because the
  macOS system rsync parser splits even bracketed literals at the first colon. Retain the SCP
  fallback notice, overwrite warning and metadata-only dry-run contract.
- **`ssh::agent` must not trust wire-supplied fields beyond the session token.** Transfer/Status
  tokens travel to the remote host as plain argv/environ and may leak there. Validate remote specs
  at consumption, place them only after argv's option separator, and use tilde-only expansion for
  local hints rather than expanding the agent's environment. Reconnection options come only from
  the locally captured session context; tokens never authorize broker decryption.
  Reject unrepresentable local path/home expansions before tool selection, preview or execution;
  String argv and glob patterns must never substitute lossy filesystem aliases. An unused native
  home does not block absolute or literal-relative hints, and `$VAR` stays literal.
  For upload globs, only the caller's pattern can select multiple paths. The session directory
  and expanded home remain literal even if a directory name contains glob metacharacters.
- **Transfer failure and cancellation stop child processes.** Detect a closed control connection
  even while a child is silent or has closed its output pipes. Error paths terminate and reap the
  child; cancellation has a drop guard. On Unix, isolate and terminate the whole process group,
  retaining its identity even if the parent has exited while descendants still hold pipes.
- **Per-connection transfer tasks must stay tracked in `agent::ConnectionTasks`, not bare
  `tokio::spawn`.** `agent_handle` (the accept loop's `JoinHandle`) does not cover them —
  `agent_handle.abort()` only stops new connections, never an in-flight transfer. `handle_ssh`
  must drain `ConnectionTasks` before removing the session directory or exiting, so a still-running
  transfer's own error-path cleanup gets to finish instead of being cut off by process exit.
- **SSH argv is not SCP argv.** SCP reconnect options come only from the local session context;
  translate port, user, and control-path values to connection settings, retain supported
  connection options, and omit session/forwarding flags. Unknown options fail before transfer.
- **Rsync flags must work with the system implementation.** Availability via `--version` does not
  imply support for modern GNU options. Use per-file `--progress`, supported by macOS's rsync
  2.6.9-compatible implementation, rather than `--info=progress2`.
- **Rsync remote paths cross a shell boundary.** Escape whitespace and shell-active syntax while
  retaining `*`, `?`, and bracket glob patterns. Pin `RSYNC_OLD_ARGS=1` and `RSYNC_PROTECT_ARGS=0`
  on the transfer child so new rsync does not double-escape and older versions do not enable
  protocol argument protection from ambient settings. SCP retains its own operand handling.

## SSH secret broker

- **Broker CLI descriptions retain snapshot identity.** Local describe encodes source paths only
  in text rows; workspace/source hashes, payload bytes and policy matching remain raw. Missing
  policy diagnostics encode the supplied selector without validating it as a new policy name.

- **Policy writers share a persistent `ssh-secret-broker.lock`.** Add, remove, local update and
  remote enrollment lock before the final store read and retain the guard through private atomic
  persistence. Updates recheck the exact reviewed target after confirmation; a changed or removed
  target fails rather than being restored, while unrelated policies retain their latest state.

- **The session token is transport correlation, not broker authorization.** A remote peer that
  learns `SHINE_SSH_TOKEN` still must satisfy the session's exact direct allow-list or an exact
  local workspace policy. Every broker wire field is bounded, rejects control characters, and is
  treated as untrusted input.
- **Direct requests always require a local TTY confirmation and decrypt only `KEY_SECRET`.** They
  never use the plaintext fallback accepted by ordinary `env run`, and
  `--trust-remote-session` never suppresses direct-request confirmation.
- **Workspace authorization binds the whole request.** Matching includes SSH target, workspace
  bytes/hash, every source path and byte hash, mode, complete declared-secret set, exact release
  mapping, and exact argv. The local agent must reject rather than partially match any difference.
- **All-declared release is expansion, never a wildcard.** `--release-all-declared` resolves the
  current immutable snapshot into a sorted explicit release list before policy creation or update.
  A future declared secret/source change must invalidate the old policy and require review; runtime
  matching must never reinterpret the stored list as “whatever exists now.”
- **Workspace files are read once per broker run.** The remote snapshot sent for authorization and
  the values later merged into the child environment derive from the same in-memory bytes; never
  re-open a source after the local agent approves its hash.
- **Broker values preserve complete source order across plain and secret declarations.** A later
  secret hides earlier plain values even without release; later plain values suppress earlier
  secrets in both the local response and remote merge. Only the winning approved secret source is
  released. Policy identities still bind every source and the complete declared-secret union.
- **Broker policies are local security state.** `<shine_dir>/ssh-secret-broker.toml` must not be a
  symlink, must be owned by the current Unix user, and must have mode `0600`; writes use an atomic
  same-directory temporary file. Remote enrollment is allowed only in the explicit trusted mode
  and still requires local confirmation.
- **Broker operations are serialized per SSH session.** A local confirmation keeps the SSH child
  paused and the TTY in its pre-SSH canonical/echo state through the subsequent GPG/age operation,
  then an RAII guard restores raw termios and resumes SSH on success or every error path. Dropping
  the guard immediately after the yes/no prompt breaks terminal pinentry and permits concurrent
  requests to corrupt each other's TTY interaction.
  The private interaction port owns terminal mechanics and the returned guard only. Mode/policy
  authorization, nonce claims and the operation lock remain with the broker coordinator; a mock or
  successful prompt is never itself secret-release authority (ADR 0128).
- **Broker UI is rendered only inside the local-TTY guard.** OpenSSH raw mode disables normal LF
  cursor handling, so inspect/enrollment details printed before termios restoration form a
  staircase and can interleave with the remote shell. Confirmation accepts plain `y`/`yes` and
  those exact values inside the standard bracketed-paste wrapper; arbitrary ANSI/control-decorated
  input remains a rejection.

## Missing App sources

- **App installation ownership survives source removal.** Installed categories remain visible
  even when their effective category or source file disappears. List/update/upgrade explain
  preservation and point to receipt-based uninstall. Uninstall selects the original category's
  receipts, never another category's matching destination; missing external metadata must not
  block receipt-owned removal. JSON ownership comparisons use the recorded managed keys when
  source metadata is unavailable. Dry-run preserves files and receipts and reports user-modified
  content as preserved. Missing destinations clear receipts on execution while leaving recorded
  backups in place. Unavailable source code cannot supply teardown.

## Update check

- **Maintenance advisories are independent of release and safety gates.** Four check frequencies
  (every invocation, minute, hour, day) are separate from execution cost and per-action reminder
  cooldown. Only ordinary terminal-stderr invocations run automatic maintenance; help, completion,
  automation/authoring, theme, migration, cleanup, and recovery routes stay outside it. Explicit
  `state check` is config-independent and synchronous. Required patch upgrades keep their existing
  `update_check::maybe_notify` policy and must never be silently converted to eventual checks.
- **Maintenance output forms a distinct stderr block.** Findings and explicit incomplete-check
  warnings share bold yellow emphasis using stderr color support (including `NO_COLOR`). Append
  one blank line after a nonempty block, never after an empty or cooldown-suppressed result.
- **Heavy advisory checks outlive the calling CLI without inheriting its terminal.** The detached
  worker has null stdio, performs only registered read-only probes, and writes bounded typed cache
  results. Normal invocations only display results present at their start. User/config/native scope,
  build and rule revision isolate caches; OS locks, pending tickets, leases, timeouts and failure
  backoff bound duplicate work. Cache/worker failures cannot fail ordinary commands.
- **Cleanup invalidates in-flight maintenance results.** `clear serve` advances the cache generation
  and clears its action state in the selected config scope. A worker may publish only when both its
  generation and per-rule ticket/revision still match. Never hold a state lock during native probes
  or unlink an OS lock file while another process may hold it. A superseded explicit `state check`
  reports a retry warning and exits nonzero without a completion summary or stale cache writes;
  automatic advisories silently discard superseded results. See ADR 0108.

- **Release-cache warnings encode error chains only when printed.** Cache write, cooldown and
  invalidation failures retain their best-effort behavior; encoding grants no success or authority.
- **A failed or rate-limited version check must never fail the user's command** (`main.rs`,
  commits `605fdd8`, `f033a25`). Network errors are tolerated; rate-limit cooldowns are cached.
- **`preview` is not a release baseline.** Version comparisons and release notes must use the
  latest stable `v*` tag (see `conventions.md` § Versioning).
- **A targeted `shine upgrade <TARGET>` must not mutate other targets.** App filtering happens
  before stale-entry handling, shell filtering happens before link/template reconciliation, and
  managed sys apply receives the selected item. Filtering only the report after a global upgrade
  would violate the command's user-visible scope.
- **Preset selectors preserve literal identity.** Install, uninstall, upgrade and inspection must
  retain leading/trailing whitespace in category names rather than selecting a trimmed sibling.
  Reject entirely blank operands without rewriting nonblank ones. Keep existing canonical suffix
  normalization, ambiguity checks, metadata command-name validation and approval/execution gates.

## Tests

- **Built-in preset contracts exercise shipped inputs through production owners.** The integration
  target reads the actual embedded bundle and calls Core/CLI entry points; it must not introduce
  a second metadata scanner, destination resolver or planner. Keep CLI assembly and generic engine
  safety tests with their owners. Test relocation preserves assertions and platform gates, including
  captured data-directory independence and capability-block CRLF/update behavior (ADR 0147).

- **Env-var mutation in tests must hold `crate::test_support::env_lock()`** — a single shared
  guard used across the lib/bin boundary (it is deliberately *not* `#[cfg(test)]`-gated because
  `cfg(test)` does not cross that boundary). The guard restores the captured environment and cwd
  before releasing its mutex, including on panic. Manual cleanup must not substitute removing
  a variable for restoring its original value.
- **Tests that touch real system paths** (e.g. docker-engine's `/etc/docker/daemon.json`) must
  additionally hold the cross-process admin test lock for their full body. It uses the same
  persistent OS file-lock implementation as lifecycle locks; errors fail the test, timeout never
  revokes a live owner, and release never unlinks the lock file (ADR 0113).

## One-operation external code consent

Trusted human-facing lifecycle review may obtain one-time consent for exact external Preset code
alongside Plan confirmation. Temporary grants are private Core runtime state, cleared after review,
and carried only in the non-serializable ApprovedOperation. Execution reinstalls those exact
identities and re-plans against fresh input; changed source, state or configuration rejects approval.
No persistent grant is written. Automatic `--yes` and read-only/AI review use the ordinary path and
remain blocked without persistent trust. Shell live always needs Development trust. Explicit
info/update generator evaluation retains its persistent-grant requirement. Author statements are
review data, not trust identity; env/admin remain per-operation executor contracts. See ADR 0091.

- **App code analysis is private preparation, not executable report input (ADR 0150).** Typed
  triggers select entries; Core prepares bounded source facts outside lifecycle locks and compares
  each entry's declaration/environment contract independently. Locked replanning only consumes
  exact evidence. No-Plan explicit evaluation and the final script launcher require it before
  snapshot materialization. File-local failures may preserve independent evaluation; terminal
  cancellation/budget/analyzer failures stop new work. Unsupported code retains coverage gaps and
  existing trust requirements. See [code analysis](code-analysis.md) for rules and validation scope.

- **Non-fatal teardown errors exclude command termination.** Cancellation and terminal analysis
  failures propagate through implicit artifact/teardown orchestration before uninstall removes any
  further file or receipt. An outer approved-method error check after removal is too late.
- **Recovered syntax is never usable evidence.** Check anonymous missing punctuation as well as
  named syntax errors. Unsupported static module spelling must retain a coverage gap; erased
  type-only module references do not expand the runtime dependency graph (analysis rule version 2).
