# Preset Authoring

Internal authoring guide for embedded and external Shine presets. Public command usage belongs in
the bilingual manual; design rationale belongs in ADRs; behavioral safety rules belong in
[`architecture/invariants.md`](architecture/invariants.md).

## Shared workflow

1. Prefer `shine.toml` metadata over legacy source annotations for new presets.
2. Keep commands, identifiers, and platform constraints explicit in metadata.
3. Treat every external or overlay executable entry as untrusted until it has a matching
   target-scoped trust grant; permission-table presence does not change this classification.
4. Keep generated output deterministic. Never print credentials, source URLs containing secrets, or
   raw subscription records in diagnostics.
5. `cli/build.rs` must retain `cargo:rerun-if-changed=presets`; a normal Cargo rebuild then
   re-embeds changed assets.
6. For a user-visible preset change, update the matching English and Simplified Chinese manual
   pages in the same change.
7. Use `shine preset schema --format json` when tooling needs shipped authoring report, fixture, or
   bundle contracts; never maintain a handwritten copy of those generated schemas.
8. Run `shine preset validate <path> --format json` before runtime-specific checks. It validates
   repository roots, category directories, and manifests without loading config or executing code.
9. Run `shine preset lint <path> --format json` and review its author-quality and portability
   findings. Use `--deny-warnings` only for deliberately clean CI policy.
10. Run `shine preset plan <category> --platform <platform> --format json` for every supported target
   platform. Treat it as a hypothetical empty-host report, never as an approval or dry-run.
11. When changed behavior needs repeatable assertions, put them in category-local `shine.test.toml`.
    Run existing or new fixtures with `shine preset test <category> --format json`. Fixtures may contain
    bounded synthetic observations but never executable setup/teardown, actual credentials, or private machine paths.
12. When a bundle is requested, build it with `shine preset pack`, outside the category. Fix every policy
    diagnostic; `--force` controls output replacement only.
13. Capability declarations are optional, target-local author statements. Do not repeat commands,
   script paths, or managed destinations already expressed by typed metadata, and do not add empty
   tables. Keep environment inputs/sensitivity and Administrator requirements explicit whenever
   Shine injects or elevates them. Shell and Sys may use category `permission_defaults`, with entry
   declarations replacing the default. Schema-v2 `opaque_code = "unrestricted"` remains accepted
   for compatibility, but all arbitrary code is classified as unisolated independently. Bundle v3
   reports that classification and the author-statement source. Never place argv, values,
   ciphertext, credentials, or physical checkout paths in declarations.
14. After changing a built-in App destination or App/Shell file selector, run
   `SHINE_UPDATE_PRESET_CAPABILITIES=1 cargo test --test builtin_presets --target-dir target built_in_preset_platform_capability_docs_are_current`
   and commit both regenerated public-manual blocks.

For a 1.x source, begin with `shine preset migrate <path> --dry-run`. The reviewed migrator may
rebase only exact released metadata or apply safe structural App edits; it never supplies opaque
permissions, splits a Sys dispatcher, grants trust, or edits payloads. Complete every reported
manual blocker, then rerun validate, lint, plan, and fixture tests above.

## Built-in regression ownership

When adding or changing a built-in preset, add content/platform/destination contracts under
`tests/builtin_presets/`, grouped by App, Shell or Sys; shared inventory and capability-document
checks cover the bundle. Run `mise exec -- cargo test --test builtin_presets --target-dir target`.
The same target participates in workspace nextest runs and the three native-platform CI jobs.
Use the existing production embedded reader, snapshot capture and Core APIs, not a second parser.

Keep script logic tests beside the TypeScript preset; `mise exec -- bun run --bun check:ts`
typechecks and automatically discovers tests under `presets/`. Category-local `shine.test.toml`
remains appropriate for structured authoring Plan expectations, not executable script assertions.
Engine safety/recovery and CLI adapter/output regressions stay beside their respective owners.
Preset changes trigger the existing Rust regression hook; TypeScript changes also trigger Bun.
See [ADR 0147](decisions/0147-built-in-preset-contract-tests.md).

## AI authoring boundary

The portable [skill](../../skills/shine-preset-author/SKILL.md) owns the AI authoring workflow
and authorization boundary. Keep kind-specific rules in its App/Shell/Sys references and conditional
fixture/bundle/dry-run procedures in its verification reference. Load only what the request needs;
do not copy those procedures here. Source edits still require JSON validation/lint and hypothetical
planning per target platform. Scaffolding and runtime dry-runs both need temporary config isolation.

`core/src/runtime/validation.rs` owns discovery and the schema-v1 report;
`cli/src/preset_validation.rs` is the terminal adapter. Domain parsers in Core own App/Shell/Sys
rules so runtime and static validation do not become independent schemas.
The validator is routed before `Config::load_or_init()` and must
remain free of config initialization, update checks, process execution, network access, and writes.
Validate the effective `macos`, `linux`, and `windows` branches on every host, including any
declared `unix` compatibility fallback. New diagnostic codes are API surface; keep them stable
within schema version 1.

The skill directory is distributed in the crate but is not embedded as runtime presets. Validate
its Agent Skills frontmatter and directory-name parity after edits. See
[ADR 0033](decisions/0033-skill-first-ai-preset-authoring.md) and
[ADR 0082](decisions/0082-agent-instruction-scope-and-authority.md).

## Shell preset category

Create `presets/shell/<category>/shine.toml` and the source files it declares. A minimal native
entry is:

```toml
description = "What this category does."

[[files]]
source = "your_script.sh"
target = "mycommand"
needs_source = false
```

- Native Unix scripts normally use a `#!/bin/bash` shebang. When no explicit metadata description
  is present, Shine can parse the leading `# ` comment block immediately after the shebang.
- `needs_source = true` exposes a shell function instead of a direct launcher; use it only when the
  command must mutate the parent shell.
- `platforms` accepts exact `macos`, `linux`, and `windows` selectors; `unix` is the compatibility
  group for macOS and Linux. Exact and group selectors are ORed, and an empty array is invalid.
- Only `[[files]]` entries become commands. Sibling helper modules are deployment material, not
  activation receipts.

### Bun shell entries

A cross-platform TypeScript/JavaScript command may use:

```toml
[[files]]
source = "command.ts"
target = "command"
runtime = "bun"
```

Rules:

- Bun is an external prerequisite. Shine checks for it but never installs it.
- `runtime = "bun"` accepts `.ts`, `.js`, `.mts`, and `.mjs`; it cannot combine with
  `needs_source = true` because a subprocess cannot modify its parent shell.
- The installed command is a Shine-managed regular launcher, not a symlink. Ownership and removal
  depend on its marker and target contract; see the Bun launcher invariant.
- Use a leading `//` block or the metadata `description` field. Explicit metadata wins.
- Static substitution remains opt-in through `transforms = ["template"]`; JS/TS does not support
  the shell-only `# shine-template: true` annotation.
- Embedded Bun scripts must remain self-contained: only relative modules, `node:*`, `bun`, and
  `bun:*` imports are allowed. `bun run check:ts` scans production preset imports for this rule.
- External/overlay scripts may use registry dependencies when their physical category root contains
  a committed `package.json` and `bun.lock`. The pair is required, any `trustedDependencies`
  declaration is rejected, and local `node_modules/` trees are never copied.
- Shine uses `--no-install` without that pair and `--install=fallback` with it. It does not run
  `bun install` or own Bun's cache; the author must generate and verify the lock in preset CI.

A Bun entry may request runtime env injection:

```toml
env = [{ source = "KEY", sensitivity = "plain" }, { source = "SOURCE", target = "TARGET", sensitivity = "plain" }]
```

Each ordered entry requires `source` and `sensitivity`; optional `target` defaults to `source`.
Core derives environment permissions from these inputs. Legacy string entries are accepted only
by `preset migrate`, which reads their explicit permission sensitivity. Names are validated and
duplicate targets are rejected at metadata load. Avoid `SHINE_CONFIG_DIR` and `SHINE_PRESETS`
as final targets, including Windows case variants. For declared inputs, ordinary Bun uses
`shine --config-dir <root> env run --no-workspace --with ... -- bun <policy> <script>`.
Transformed Live Bun resolves the declarations in the renderer process. Both require
`shine` and `bun` on `PATH` and decrypt `KEY_SECRET` per invocation. Ordinary Bun without
inputs starts directly. Runtime `env` and static `template` transforms are
independent and may be combined. Current input rules follow
[ADR 0151](decisions/0151-structured-preset-environment-inputs.md); the
[original launcher design](../bun-shell-preset-env-injection-prd.md) predates structured inputs.

### Shell verification

For Shell, App and Sys checks, start with a fresh custom runtime and clear inherited
`SHINE_PRESETS`. An explicit base takes [precedence](decisions/0197-source-selection-and-interrupted-rebinds.md)
over the temporary tree. Replace angle-bracket placeholders before running these examples.

```bash
(
  set -e
  unset SHINE_PRESETS
  cargo build --target-dir target
  preset_check_dir=$(mktemp -d)
  mkdir -p "$preset_check_dir/shine/presets/shell"
  cp -R "presets/shell/<category>" "$preset_check_dir/shine/presets/shell/"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- shell list
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- shell info "<category>"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- shell install "<category>" --dry-run
  printf 'Temporary verification directory: %s\n' "$preset_check_dir"
)
```

The dry-run validates deployment inputs and prints intended links without extracting, snapshotting,
rendering, linking, recording a manifest, or editing profiles. Add targeted metadata, launcher, and
install/uninstall round-trip tests for new behavior.

## App preset category

Create `presets/app/<category>/shine.toml`. Prefer metadata over the legacy `shine-dest:` source
annotation:

```toml
description = "Managed application configuration."
dest = "~/.config/example"

[[files]]
source = "config.jsonc"
transforms = ["jsonc-to-json", "template"]
```

- A per-file `dest` overrides the category destination. Structured platform data destinations and
  privileged destinations must use the supported metadata model; do not reproduce destination
  resolution in an artifact script.
- `jsonc-to-json` strips comments; `template` replaces `@@VAR_NAME@@` from the active `[env]` table.
  Transforms compose in declaration order.
- `@@VAR@@` is the delimiter for every file type. Quote YAML placeholders when they begin a scalar;
  native-typed YAML env rendering is not supported. See
  [ADR 0013](decisions/0013-template-delimiter-policy.md).

### Lifecycle hooks

Categories may declare `post_install` and `post_upgrade` as a command table or array of command
tables. Both run direct argv commands only when the category actually changed:

- `post_install` runs after an install that writes at least one file, including
  `--replace-managed`.
- `post_upgrade` runs after an upgrade that writes or installs at least one file.
- External preset/overlay hooks require `shine trust grant app/<category>` after review.
- Command hooks receive only their declared `[env]` mappings in addition to the process baseline;
  they do not receive the fixed `SHINE_APP_*` contract.
- `show_output = true` prints successful stdout; otherwise success is quiet.

A hook may instead declare `script` plus an optional `runtime = "bun"`. Script hooks are resolved
from the same immutable Preset snapshot as generators and artifacts, receive their declared `env`
mapping plus the fixed `SHINE_APP_*` contract, and execute inside the parent lifecycle Plan. The
script path needs a Preset `execute` permission and Bun needs a command declaration. `command` and
`script` are mutually exclusive; `runtime` is valid only with `script`. Never use a command hook to
recursively launch `shine app artifact apply`: that mutation owns a separate Plan. Command-hook
inputs remain required; script-hook inputs follow artifact semantics and may be absent, in which
case the Plan binds the missing state and execution omits the variable.

Use a command hook for a direct reload/setup command, a script hook for a snapshot-bound lifecycle
script, and an artifact when the action must remain an explicit user invocation.

### Generated files

An app file may declare:

```toml
generator = {
  script = "generate.ts",
  runtime = "bun",
  env = [{ source = "SOURCE_URL", sensitivity = "plain" }],
  when_env = "SOURCE_URL",
  auto = false,
}
```

- A static `source` remains mandatory as fallback and stable manifest identity.
- When enabled, UTF-8 stdout becomes the effective source before normal transforms and install
  strategies.
- `auto` defaults to true. Automatic generators may run during approved install/upgrade, but never
  during read-only status/update.
- `auto = false` keeps implicit status local-only and preserves the installed snapshot during
  upgrade. Install still generates; `shine app refresh <category> [source] [--force]` is the
  explicit refresh path.
- Only declared `generator.env` values are injected; `_SECRET` values are not decrypted.
- External preset/overlay generators require target-scoped trust and are deadline/output
  limited.
- Failure preserves an existing managed destination as last-known-good. A first-time enabled
  generator failure is fatal.

See [ADR 0016](decisions/0016-generated-app-files-and-surge-subscriptions.md) and
[ADR 0018](decisions/0018-manual-app-generator-refresh.md). Bun generators follow the same locked
external dependency convention as Shell entries; the physical category supplying the generator
script owns the declaration.

### Artifacts

An app category can expose explicit artifact commands:

```toml
[artifact]
script = "build.ts"
teardown = "unbuild.ts"
runtime = "bun"
env = [{ source = "PROFILE_PATH", sensitivity = "plain" }, { source = "API_TOKEN", sensitivity = "secret" }]
```

- `runtime` is `native` by default. Native executes the file directly and relies on its shebang;
  Bun accepts `.ts`, `.js`, `.mts`, or `.mjs` and requires Bun on `PATH`.
- Artifact apply runs through explicit `shine app artifact apply <app-id>`. For lifecycle reuse,
  declare the script as a hook in the parent Plan; never invoke a nested artifact command
  ([ADR 0076](decisions/0076-script-hooks-share-the-parent-app-plan.md)).
- `teardown` runs through `shine app artifact remove <app-id>` and best-effort before app uninstall.
- Explicit artifact commands require a reviewed security Plan and propagate nonzero exit. Implicit
  uninstall teardown is included in the lifecycle Plan, remains non-fatal, and is safely skipped
  when external code is not allowed.
- `env` is a structured allowlist of `source`, optional `target`, and required `sensitivity`. Scripts receive only that allowlist plus
  the fixed `SHINE_APP_*` contract; Core derives the category environment declarations. Plain values are Plan-bound by hash; secret-classified names require
  opaque versions and are not decrypted by artifact execution.
- An overlay script wins only when that exact artifact path exists; otherwise the active base
  preset script remains available.
- Bun artifacts and teardown use the same locked external dependency convention. Package metadata
  in an overlay does not affect an artifact inherited from the embedded category.

See [ADR 0009](decisions/0009-app-artifact-build-explicit-command.md),
[ADR 0012](decisions/0012-app-lifecycle-post-install-and-teardown.md),
[ADR 0045](decisions/0045-specialized-app-and-profile-security-plans.md), and the
[app artifact data flow](architecture/data-flows.md#app-artifact-build-shine-app-artifact-apply-app-id).

### App verification

With `SHINE_CONFIG_DIR` set, copy the category under test into the isolated preset tree. From the
repository root (replace `<category>` with the category under test):

```bash
(
  set -e
  unset SHINE_PRESETS
  preset_check_dir=$(mktemp -d)
  mkdir -p "$preset_check_dir/shine/presets/app"
  cp -R "presets/app/<category>" "$preset_check_dir/shine/presets/app/"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- app list
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- app info "<category>"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- app install "<category>" --dry-run
  printf 'Temporary verification directory: %s\n' "$preset_check_dir"
)
```

Clean up only the temporary directory created above. For pristine embedded metadata, use a
snapshot-based test instead of unsetting isolation and loading the user's config.

Add targeted tests for destination resolution, metadata parsing, transforms, generators, hooks, or
artifact behavior as applicable. TypeScript presets must pass `bun run check:ts`.

## Sys preset

Use App categories for files, including templates and privileged destinations. Sys accepts
`split-dns` for managed settings. The retired `managed-file` declaration fails authoring checks.

Create `presets/sys/<os_id>/shine.toml` with `version = 2`:

```toml
description = "One-line OS preset description."
default_profile = "recommended"
version = 2

[[items]]
id = "neovim"
label = "Neovim"
description = "Install Neovim"

[items.detect]
kind = "command"
command = "nvim"
version_args = ["--version"]

[items.install]
kind = "package"
provider = "homebrew"
package = "neovim"

[profiles.recommended]
items = ["neovim"]
```

- Every init item declares both `detect` and `install`. Unknown versions and v1 manifests fail
  before execution.
- Detection kinds are `command`, `path`, `any`, or `dpkg`.
  `dpkg` requires a nonempty `packages` list and accepts a `conflicts` list. It reads
  `/var/lib/dpkg/status` without executing a command: every required package must be fully installed,
  and conflicts must be absent or reduced to configuration files. Planning binds the database bytes
  to approval. Package names identify installation state, not cryptographic package provenance.
- Package providers are fixed ensure-present Homebrew, Homebrew Cask, APT, pacman (Arch only), or Winget actions; they
  do not implement package upgrades. Complex installation uses one item-local script with normal
  exit status.
- Put OS-wide shell setup in `profile/base.pre.*` and `profile/base.post.*`.
- Only macOS items with `shells = ["zsh"]` can declare `phase = "login"`. Keep login code
  safe for non-interactive shells and guard any shared `pre` fallback against repeated execution.
  There is no login base template. See [ADR 0233](decisions/0233-macos-zsh-login-integrations.md).
- Each item integration declares exactly one of `path`, `env`, `eval`, `source`, `aliases`, or
  `fragment`; complex fragments live in `profile/<item>.*`.
- Named `[profiles.*]` tables select items only. Successful items are activation-additive; explicit
  `sys disable` is the removal path.
- Do not add a platform-wide dispatcher or a parallel status/update protocol.
- External or overlay install scripts and executable profile code require
  `shine trust grant sys/<item>`;
  static detection/provider metadata and declarative PATH/env/aliases remain inspectable.

Check a bootstrap item for the current OS in an isolated runtime. Substitute the
matching preset directory name for `<os_id>` and an actual bootstrap ID for `<item>`.

```bash
(
  set -e
  unset SHINE_PRESETS
  cargo build --target-dir target
  preset_check_dir=$(mktemp -d)
  mkdir -p "$preset_check_dir/shine/presets/sys"
  cp -R "presets/sys/<os_id>" "$preset_check_dir/shine/presets/sys/"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- sys list
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- sys info "<item>"
  env SHINE_CONFIG_DIR="$preset_check_dir/shine" cargo run --target-dir target -- sys bootstrap "<item>" --dry-run
  printf 'Temporary verification directory: %s\n' "$preset_check_dir"
)
```

The temporary directory isolates Shine state. System detection can still observe the host.
