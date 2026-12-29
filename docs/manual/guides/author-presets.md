---
title: Author and publish presets
sidebar_position: 12
---

# Author and publish presets

This guide covers writing new App, Shell, and Sys presets, declaring capabilities and runtime
inputs, validating with `shine preset lint` / `plan` / `test`, and packaging categories for sharing.

- Just tweaking a few built-in files or managing overlays? Start with [Customize presets with overlays](./custom-presets.md).
- Looking up exact `shine.toml` fields and defaults? See [Preset authoring schema](../reference/preset-configuration.md).

## Create category metadata

Each category has its own directory and `shine.toml`. For example, create an App category:

```bash
mkdir -p ~/dotfiles/shine-overlay/app/my-editor
cd ~/dotfiles/shine-overlay/app/my-editor
shine preset new app
```

This creates metadata only. Add `config.toml` beside it and set `dest` in `shine.toml` to the
application's configuration directory. Keep the generated `metadata_schema_version = 2`.

For other category types, create a directory under `shell/<name>` or `sys/<os>` instead and run
the corresponding command there:

| Operation | Command |
| --- | --- |
| Create an App template | `shine preset new app` |
| Create a Shell template | `shine preset new shell` |
| Create a Sys template | `shine preset new sys` |

To start from a built-in category, run `shine preset copy <kind>/<name>` from your repository or
overlay root. It creates the kind/category path.

Existing files require `--force`; review them before replacing the template. Add the configuration
files or scripts referenced by `shine.toml` and declare script access and required inputs as described
[below](#declare-permissions). Then [validate the category](#validate-and-package-a-preset) and
[preview its installation](#preview-and-install-your-category).

### Give an application file its own destination

An application category has a default `dest`, but an explicit `[[files]]` entry may override that
root. `target` stays relative to the selected root:

```toml
dest = "~/.config/my-app"

[[files]]
source = "config.toml"
target = "config.toml"

[[files]]
source = "shared/rules.list"
target = "rules/provider.list"
dest = { base = "data-dir", path = "com.example.my-app" }
```

Destination forms, platform selection, and path constraints are listed in the
[App file reference](../reference/preset-configuration.md#app-files). Preview destination changes
before upgrading an installed category; conflicting or edited files can prevent migration.

### Declare managed secret files {#app-secret-files}

Prepare the workspace file groups and encryption policy in
[Encrypt secrets and project workspaces](./secrets-and-workspaces.md#workspace-secret-files),
then add `secret_files` to the App category with `metadata_schema_version = 3`. Keep plaintext out
of the preset repository.

```toml
metadata_schema_version = 3

[dest]
linux = "/srv/example-service"

[[files]]
source = "compose.yml"

[[secret_files]]
workspace = "shine.workspace.toml"
file_group = "credentials"
mode = "production"
auto_decrypt = true
unix_uid = 1000
unix_gid = 1000
unix_mode = "0400"
```

Field defaults and supported combinations are in the
[secret-file reference](../reference/preset-configuration.md#secret-files). Before enabling automatic
plaintext release, follow [permissions, conflicts, and recovery](./app-presets.md#managed-secret-files).

## Create a preset with AI

Shine provides an Agent Skill in the source repository at `skills/shine-preset-author/`.
Install it through your AI client's skill installer or skills directory, then describe the App
configuration, Shell command, system setup, or built-in customization you want.

The skill generates a preset, validates it, and previews installation in an isolated directory.
It does not activate the preset or run its scripts. Review the result before installing it.

## Study a built-in example {#from-source-folders-to-installed-capabilities}

For a complete Shell example, copy the built-in image tools into your overlay:

```bash
cd ~/dotfiles/shine-overlay
shine preset copy shell/image-tools
```

Read `shell/image-tools/shine.toml` alongside its scripts to see how command names, Bun, supported
platforms, and environment inputs fit together. Command usage is documented in
[Image tools](../built-in-presets/image-tools.md).

## Declare runtime environment inputs {#declare-runtime-environment-inputs}

Shell Bun commands and App generators, hooks, and artifacts use structured `env` entries:

```toml
env = [
  { source = "API_URL", sensitivity = "plain" },
  { source = "SERVICE_TOKEN", target = "API_TOKEN", sensitivity = "secret" },
]
```

Use `sensitivity = "secret"` to declare a sensitive input for permission review.
This does not encrypt the value. App entries read the named user setting without
automatic decryption. For a value that varies by project, declare a Shell Bun input and read it
from the process environment at run time. Shared templates use user values.
See the [environment guide](./environment.md) for setting values and the
[input reference](../reference/preset-configuration.md#environment-inputs) for aliases, lookup rules,
and migration from legacy string arrays.

## Shell entries with an optional runtime {#shell-entries-with-an-optional-runtime}

For a JavaScript or TypeScript command, declare `runtime = "bun"` in `shine.toml`:

```toml
[[files]]
source = "my-tool.ts"
target = "my-tool"
runtime = "bun"
platforms = ["unix", "windows"]
env = [{ source = "API_URL", sensitivity = "plain" }, { source = "SERVICE_TOKEN", target = "API_TOKEN", sensitivity = "secret" }]
```

After installation, invoke `my-tool`, without the source-file extension. Every device needs Bun
in `PATH`, plus `shine` when using input injection. Shine does not install Bun; external categories
may use [locked packages](#use-locked-packages-in-external-bun-presets).

If a project still declares the retired `presets_overlay_dir`, Bun launchers with declared inputs
stop when a value would come from outside the project. Check both `SERVICE_TOKEN` and
`SERVICE_TOKEN_SECRET` with `shine env explain` (an encrypted user value can take precedence over
project plaintext).

Supported entry types and command fields are listed in the
[runtime](../reference/preset-configuration.md#runtimes) and [Shell](../reference/preset-configuration.md#shell) references.

### Use locked packages in external Bun presets {#use-locked-packages-in-external-bun-presets}

Built-in Bun presets remain self-contained. External presets and overlays may use ordinary registry
packages by committing both `package.json` and `bun.lock` in the same category directory as
the effective script:

```text
shell/my-tools/
├── shine.toml
├── package.json
├── bun.lock
├── command.ts
└── shared.ts
```

This convention also applies to Bun app artifact, teardown, and generator scripts under
`app/<category>/`. Both files are required; `trustedDependencies` is not allowed.
An overlay declaration applies only when the overlay supplies the effective script; adding package
files beside an inherited built-in script does not enable dependencies for it.

Scripts without the required manifest and lock file cannot download packages automatically.
A locked external script may download missing packages on its first execution; `list` and `info`
do not fetch them. Include the manifest and lock file when sharing a preset; do not rely on a local
`node_modules` directory being carried to another machine.

For snapshot Shell presets, package or lock changes appear in `shine update` and take effect after
`shine upgrade`. In live mode they are read on the next command invocation, while status still
reports that the installed command should be refreshed. Fully offline machines need the relevant
Bun cache already populated, or a bundled/vendored script. Native extensions, workspaces, `file:`,
`link:`, and dependencies requiring lifecycle scripts are not guaranteed currently.

Generate and commit `bun.lock` with the Bun version your preset supports. Before sharing the
preset, test dependency loading with an empty Bun cache.

## Author a system bootstrap item {#author-a-system-bootstrap-item}

A Sys category is one OS directory such as `sys/macos/`. Declare `version = 2`, then describe how
to detect and install each program. This example uses Homebrew on macOS:

```toml
version = 2

[[items]]
id = "mise"
label = "mise"
description = "Install mise without managing its versions."

[items.detect]
kind = "command"
command = "mise"
version_args = ["--version"]

[items.install]
kind = "package"
provider = "homebrew" # homebrew-cask, apt, pacman, or winget are also supported
package = "mise"

[[items.shell]]
shells = ["bash", "zsh"]
phase = "post"
when_command = "mise"
eval = ["mise", "activate", "{shell}"]

[profiles.recommended]
items = ["mise"]
```

Use `provider = "pacman"` only in `sys/arch/`, with one package name per item. It uses the
existing pacman databases; complete a full system update before bootstrap as described in
[Arch Linux preparation](../built-in-presets/system-bootstrap.md#arch-linux-preparation).

Adapt the detection, installer, and shell integration to your tool using the
[Sys field reference](../reference/preset-configuration.md#sys). Put complex item logic in
`profile/<item>.sh`; reserve `profile/base.pre.sh` and `profile/base.post.sh` for OS-wide content.
For version 1 presets, follow [the v2 migration guide](./sys-preset-v2-migration.md).

External Sys installation scripts and executable shell configuration need
[code authorization](./custom-presets.md#authorize-external-code). After linking your source, inspect
it with `shine sys list` and `shine sys info <ITEM>`, then preview with
`shine sys bootstrap <ITEM> --dry-run` before applying.

For initialization alone, declare `version = 2` in `sys/<os>/shine.toml` without adding items.
Write startup configuration in `profile/base.pre.sh` (loaded before user startup configuration)
or `profile/base.post.sh` (loaded afterwards); use `.ps1` on Windows. Follow the
[startup configuration steps](./system-init.md#refresh-initialization) for first use and later updates.

## Application artifact runtimes {#application-artifact-runtimes}

An application's `[artifact]` can also use Bun for cross-platform apply and teardown scripts:

```toml
[artifact]
script = "build.ts"
teardown = "unbuild.ts"
runtime = "bun"
env = [{ source = "PROFILE_PATH", sensitivity = "plain" }, { source = "API_TOKEN", sensitivity = "secret" }]
```

Install Bun on each machine that will run this example. Fields and restrictions are in the
[artifact reference](../reference/preset-configuration.md#artifacts). Run
`shine app artifact apply <CATEGORY>` and review its plan; follow the
[application setup workflow](./app-presets.md#build-helper-resources) for authorization and cleanup.

### Run a script after an App configuration changes

Declare `post_install` or `post_upgrade` at the top level of `shine.toml`, before any table headers.
Each accepts one hook or a list. For example:

```toml
post_upgrade = [{ script = "refresh.ts", runtime = "bun", env = [{ source = "API_URL", sensitivity = "plain" }, { source = "API_TOKEN", sensitivity = "secret" }] }]

[permissions]
schema_version = 1
network = [{ scope = "host", host = "api.example.com" }]
```

Adjust the permissions to match the script's access. Hook fields are in the
[reference](../reference/preset-configuration.md#hooks); trigger timing and failure handling are in
[application setup](./app-presets.md#build-helper-resources). Do not call artifact lifecycle commands from hooks.

### Paths available to App scripts

Use the [App script path reference](../reference/preset-configuration.md#app-script-paths) to select
an output location. Source directories are temporary; retained output belongs in the state/cache
directories.

## Describe capabilities and required inputs {#declare-permissions}

Declare the access your scripts need in `shine.toml`. Use `[permissions]` for an App category,
`[files.permissions]` for a Shell command, or `[items.permissions]` for a Sys item. Tables are
optional, but App code checks require declarations for the behavior they identify.

For example:

```toml
[permissions]
schema_version = 1
filesystem = [
  { access = ["read", "write"], base = "home", path = ".config/example" },
]
network = [{ scope = "host", host = "api.example.com" }]
```

Use the [capability reference](../reference/preset-configuration.md#permissions) for path bases,
network scopes, and shared defaults. Do not duplicate inputs or operations already declared by
other metadata fields.

**Scripts are not sandboxed.** Declarations do not grant trust or administrator access. Declare
inputs explicitly, and use `administrator = true` when administrator access is required.
For how end users inspect and grant trust, see
[Authorize external code](./custom-presets.md#authorize-external-code).

## Validate and package a preset {#validate-and-package-a-preset}

Run these checks from the category directory:

```bash
shine preset validate .
shine preset lint .
shine preset plan . --platform macos
```

`validate` checks metadata and referenced files. It also accepts a preset repository root or a
`shine.toml` file. Both checks cover supported platform declarations regardless of your current OS.
`lint` reports portability and code-declaration issues; fix errors and review warnings before
proceeding. If lint cannot load the category, use `validate` to find the input error.

Run `plan` for each supported platform: `macos`, `linux`, or `windows`. It simulates a first
installation and reports permissions and blockers without running scripts or changing installed
configuration. To inspect your actual environment, use the installation command's `--dry-run`.

For repeatable tests, add `shine.test.toml` to the category and run `shine preset test .`. Tests
describe starting conditions and expected results without executing scripts. The source repository's
`examples/presets/` directory contains App, Shell, and Sys examples. Use relative paths and supported
placeholders such as `${HOME}` in tests that must work on other machines. `plan` and `test` accept
one category at a time.

To distribute a reviewed category, write the bundle outside its source directory:

```bash
shine preset pack . --output ../../my-editor.shine-preset.tar.gz
```

The bundle excludes `shine.test.toml`. Use `--force` only to replace an existing output; it does not
bypass validation or allow output inside the category, including through a symbolic link.

## Check App code before execution {#check-app-code-before-execution}

Before distributing App scripts, run:

```bash
shine preset lint <PATH>
```

Shine checks Bun generators, script hooks, artifacts, teardown scripts, and supported local
JavaScript/TypeScript dependencies. Fix blocking findings at the reported file and line: declare
the access the script needs, or change the script to match its declarations. Parse failures also
block execution. Trust, `--yes`, and `opaque_code = "unrestricted"` (which marks code whose effects
cannot be statically listed) do not bypass these checks.

Common declarations include:

| Script behavior | Required declaration |
| --- | --- |
| Fetch from `https://example.org/data` | Network host `example.org` |
| Read `in` with `Bun.file('in').text()` | Filesystem `read` on `in` |
| Copy a file with Node `copyFile` | `read` on the source and `write` on the destination |
| Rename a file with Node `rename` | `remove` on the source and `write` on the destination |
| Read a configured environment value | An `env` entry with `source`, optional `target`, and `sensitivity` |

The script reads the `target` name from an environment mapping. Only documented fixed variables
are exempt from declaration; a `SHINE_` prefix alone is not an exemption. Never put environment
values or URL credentials in capability declarations.

Run `lint` even if `plan` or `test` succeeds: those commands check only scripts selected by their
simulated inputs, while lint checks all App script entries, including inactive generators.

Static checks cannot cover every effect of a script. Passing lint does not prove that code is
safe; review the code and complete the normal authorization steps before running it.

## Preview and install your category {#preview-and-install-your-category}

After validation, link the directory containing `app/`, `shell/`, or `sys/`, not the category
directory itself. For the `my-editor` example above:

```bash
shine preset overlay link ~/dotfiles/shine-overlay
shine app info my-editor
shine app install my-editor --dry-run
```

Check the source, destination, required inputs, and permissions in the output. When ready, install
and confirm the plan:

```bash
shine app install my-editor
```

After editing this installed preset, inspect changes with `shine update app/my-editor` and apply
them with `shine upgrade app/my-editor`. Unlinking the source does not uninstall it; use
`shine app uninstall my-editor --dry-run` to preview removal, then omit `--dry-run` to proceed.

For Shell categories, use `shine shell install <CATEGORY> --dry-run`, then install without
`--dry-run` and open a new terminal. For Sys items, use `shine sys bootstrap <ITEM> --dry-run`
before applying. See the [Shell guide](./shell-presets.md), [App guide](./app-presets.md), and
[system guide](./system-init.md) for prerequisites, updates, removal, and recovery limits.

## Tool compatibility {#tool-compatibility}

For editors and CI, add `--format json` to the authoring commands. Validation errors fail the
command; warnings do not. Use `preset lint --deny-warnings` if reviewed warnings should also fail CI.

Run `shine preset schema --format json` for the report and `shine.test.toml` formats supported by
your installed version. After upgrading Shine, check that your tools still support these formats.
If a JSON report indicates an incomplete run (`complete = false` or nonempty `unfinished_cases`),
resolve the reported issue before accepting the result.

## Migrate a 1.x source {#migrate-a-1x-source}

Preview the active external source and overlay, or name a repository, category, or manifest:

| Operation | Command |
| --- | --- |
| Preview active external sources | `shine preset migrate --dry-run` |
| Preview this source's migration | `shine preset migrate ./my-presets --dry-run` |
| Apply after reviewing the preview | `shine preset migrate ./my-presets` |

Review the metadata diff before confirming; the default answer is No. Migration changes only
`shine.toml` and backs it up before writing. It does not change scripts, data files, environment
values, installed resources, or trust. Resolve entries reported as needing manual migration.
Version 1 Sys presets require the [v2 migration guide](./sys-preset-v2-migration.md).

Use `--yes` only after review. For automated inspection, use `--format json --dry-run`; applying
with JSON output also requires `--yes`. JSON reports do not include file contents or diffs.

A managed Git overlay is read-only. Migrate and validate its upstream checkout, commit and push
the changes, then run `shine preset pull` on each consuming device.

If migration reports mixed LF/CRLF line endings, choose one style for that file and retry.

After migration, validate the category and use the normal install or upgrade command to apply it.
Review changed external code again when prompted.
