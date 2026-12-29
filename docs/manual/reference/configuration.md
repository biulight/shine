---
title: Configuration reference
sidebar_position: 2
---

# Configuration reference

Shine stores global configuration and state under `~/.shine/` and creates `config.toml` when needed.
On Unix, when `SUDO_USER` identifies the invoking user, home-relative paths use that user's home.

For setup instructions, see [Manage environment variables and command wrappers](../guides/environment.md),
[Encrypt secrets and project workspaces](../guides/secrets-and-workspaces.md), or
[Customize presets with overlays](../guides/custom-presets.md). Category-level `shine.toml` fields are in
[Preset authoring schema](./preset-configuration.md).

## Which configuration file do I edit?

| File | Scope | Typical use | Commit to Git? |
| --- | --- | --- | --- |
| `~/.shine/config.toml` | Global (user) | Preset source/overlay, encryption defaults, global `[env]` and `[[env_proxy]]` | No |
| `~/.shine/shine.env.toml` | Global (user) | Global environment overrides (no `[env]` header) | No |
| `shine.config.toml` | Project root | Execution values, encryption settings and proxy restrictions | Only non-sensitive values |
| `shine.env.toml` | Project root | Project environment overrides (no `[env]` header) | Only non-sensitive values / ciphertext |
| `shine.workspace.toml` + `.env*.shine.toml` | Project root | Layered modes (`development`, `production`), encrypted secrets, and secret file groups | Yes (after sealing secrets) |
| `shine.config.local.toml` | Project root (machine-local) | Personal `hybrid_decrypt_backend` override next to a workspace | Never (gitignore) |
| `<category>/shine.toml` | Preset author | Metadata for a custom App, Shell, or Sys preset ([schema](./preset-configuration.md)) | Yes |

## Common global fields

Add only the settings you need to `~/.shine/config.toml`, replacing example paths and recipients.
Keep secret values encrypted rather than placing them directly in `[env]`.
If using a device with a backup recipient, [test the age recipient combination](../guides/secrets-and-workspaces.md#test-age-recipients) first.

```toml
presets_dir = "~/dotfiles/shine-presets"
# Use live only for preset development.
external_shell_mode = "snapshot"
presets_overlay_git = "https://example.com/team/shine-overlay.git"
presets_overlay_git_branch = "main"
app_default_dest_root = "~/.config"
sync_terminal_theme = true
gpg_recipients = ["user@example.com", "team-backup@example.com"]

secret_backend = "age"
age_recipients = ["age1tag1qexample...", "age1qteammate..."]
age_identity = "~/.shine/age/identity.txt"
age_identities = ["C:/Users/<user>/AppData/Local/age-plugin-phone/identity-....txt"]

[env]
HTTP_PROXY_PORT = "6152"
SOCKS5_PROXY_PORT = "6153"
PROXY_HOST = "127.0.0.1"
PROXY_NO_PROXY = "localhost,127.0.0.1,::1"
IMAGE_QUALITY = "80"
IMAGE_MAX_WIDTH = "1920"
IMAGE_MAX_HEIGHT = "1080"
API_URL = { value = "https://api.example.com", description = "API endpoint" }
```

| Field | Purpose |
| --- | --- |
| `presets_dir` | Replace built-in presets with a complete external preset directory |
| `external_shell_mode` | External shell deployment mode; `snapshot` by default, optionally `live` |
| `presets_overlay_dir` | Local directory whose files override matching preset files; cannot be combined with `presets_overlay_git` |
| `presets_overlay_git` | Git overlay URL managed under `~/.shine/overlay/`; global configuration only |
| `presets_overlay_git_branch` | Tracked overlay branch; omit for the remote default branch |
| `app_default_dest_root` | Default root for legacy application presets without a destination |
| `self_install_dest` | Additional Shine executable path kept in sync by `shine self upgrade` (managed via `shine self install --dest`) |
| `sync_terminal_theme` | Automatic terminal theme synchronization in managed Unix profiles; defaults on and is global-only |
| `gpg_recipients` | Default GPG recipients for `shine env secret encrypt` |
| `secret_backend` | Default secret backend; `gpg` when omitted |
| `hybrid_decrypt_backend` | Preferred local decryption backend (`"gpg"` or `"age"`) for hybrid workspaces |
| `age_recipients` | Default encryption recipients for age |
| `age_identity` | Identity file for `age:` ciphertext; may default to `~/.shine/age/identity.txt` |
| `age_identities` | Additional identity-file paths, merged after `age_identity` and deduplicated |
| `[env]` | Values used by templates and shell helpers |
| `[[env_proxy]]` | Use `shine env proxy install` to record `command`, `mappings`, `source` and `grant_id` together. Legacy rules use `with`. Change `enabled` (default `true`) with `enable` or `disable`. Only a matching installation can inject values. |

For legacy `gpg_key_id`, `[env.encryption].recipient`, or `age1se...` recipients, preview changes
with `shine state migrate --dry-run`, then run `shine state migrate` after review. Ordinary reads
do not rewrite these settings. See [encryption setup](../guides/secrets-and-workspaces.md#encrypt-values-with-gpg)
and [age identities](../guides/secrets-and-workspaces.md#use-age-identities) before resealing.
Phone recipients (Windows and macOS) require a separate [manual conversion](../guides/secrets-and-workspaces.md#experiment-with-phone-authorization-on-windows).

## Environment variables

| Variable | Effect |
| --- | --- |
| `SHINE_CONFIG_DIR` | Override the default `~/.shine` configuration and state directory (overridden by `--config-dir`) |
| `SHINE_PRESETS` | Override the base preset directory for the current command |
| `SHINE_SYNC_TERMINAL_THEME` | Override `sync_terminal_theme` for `--auto` profile sync (`0` disables; any other value enables) |
| `SHINE_TERMINAL_THEME` | Current terminal appearance (`light` or `dark`) used by `shine theme sync` |
| `NO_COLOR` | Disable colored terminal output when set |
| `SUDO_USER` | On Unix, resolves `~` to the invoking user's home directory |

## External-code trust

Before executing external preset code, review what it will run and access. Interactive confirmation
can authorize the listed code for one operation without saving trust. Automation and `--yes`
require an existing grant. Live Shell presets require development trust, which also authorizes
future edits. Explicit `--run-generators` checks require an existing grant too.

Use the following commands to inspect and manage trust. Do not edit `~/.shine/trust.toml` manually
or put grants in project configuration.

| Operation | Command |
| --- | --- |
| Inspect an App category without granting trust | `shine trust inspect app/example` |
| Inspect a Shell command without granting trust | `shine trust inspect shell/tools/my-command` |
| Grant snapshot trust for one target | `shine trust grant app/example` |
| Grant snapshot trust for all currently active targets | `shine trust grant preset` |
| Grant development trust (allows future edits from this local source) | `shine trust grant app/example --development` |
| List existing grants | `shine trust list` |
| Revoke trust for a target | `shine trust revoke app/example` |

A snapshot grant covers the entire preset category and its reviewed target, source layers and
capabilities. Changes require review again. `--development` allows future code edits from the
displayed local source. Review the grant again if the target, capability, source layer or physical
directory changes, including when a parent link points elsewhere. For a managed Git overlay, a
different repository or selected branch also requires review. Always check the operation plan.

The `preset` target covers currently active targets, not future additions. Old grants may require
renewed review even if they remain listed and can be revoked. Retired `allow_app_hooks` and
`allow_sys_code` fields no longer grant trust; use the trust commands above.

## Environment entry formats and descriptions

`[env]` in global and project configuration, plus every `shine.env.toml` override, accepts a string or
a detailed value:

```toml
[env]
PLAIN_VALUE = "example"
DETAILED_VALUE = { value = "example", description = "Example value used by build tasks" }
```

- A string suits a value that needs no explanation.
- Detailed `value` behaves like a string in `env get`, template replacement, secret encrypt/export,
  and `env run --with`.
- `description` appears only in `shine env list` and is never passed to templates or children.
- Inline descriptions override the same key in the preset `<presets>/env.toml` catalog.
- `shine env set` preserves the description of an existing detailed entry.
- Strings and detailed entries containing only `value` inherit lower-layer descriptions. An explicit
  `description` replaces the inherited description; an empty string clears it and disables catalog
  fallback.
- Invalid numbers, arrays, or tables without a string `value` report file and key instead of being
  ignored.

## Project configuration

Commands that need project values search upward for the nearest `shine.config.toml`.
If it cannot be read, repair it before retrying. Run `shine init` outside an existing
project to create this file with an empty `[env]` table. Any `shine.env.toml` already in
that directory starts supplying project values.

Use `[env]` for project values. Set `secret_backend`, `age_recipients` and `gpg_recipients`
at the top level, before `[env]`:

```toml
secret_backend = "age"
age_recipients = ["age1qteammate..."]

[proxy]
disable = ["gh"]

[env]
API_URL = "https://staging.example.com"
```

Preset sources, overlays, shared templates and installation
settings such as `external_shell_mode`, `app_default_dest_root` and `self_install_dest`
come from user settings. Check old scripts before running them. `shine preset link` and
`shine preset unlink` change user settings even inside a project.

If the project used its own overlay, check `shine env explain KEY` for each credential
and its `KEY_SECRET` counterpart. Set the intended project values before removing the
obsolete overlay setting to avoid falling back to personal credentials.

A mapping in the user `config.toml` alone cannot authorize automatic injection.
In `shine.config.toml`, a single disabled `[[env_proxy]]` entry or a command listed
once in `[proxy].disable` keeps injection off. Shine 2.14.2 ignores `[proxy].disable`.
Keep existing disabled entries when working with older installations.
An enabled legacy project rule or duplicate entries, including a command in both
forms, block that command. Run `shine env proxy list` from the project and
[review the wrapper and rules](../guides/environment.md#install-a-transparent-wrapper-for-fixed-credential-variables)
before making changes.

For old `config.toml`, `.env.toml`, or global `env.toml` files, follow
[legacy configuration recovery](../troubleshooting.md#shine-reports-an-old-configuration-file-after-upgrading-to-040).

## Directory and source precedence

Shine resolves relative `--config-dir`, `SHINE_CONFIG_DIR` and `SHINE_PRESETS` paths where you
invoke it. Child processes inherit absolute paths. A task with `--cwd` keeps those paths while
nested Shine commands discover the project in the task's working directory.

Shine uses `--config-dir` first, then `SHINE_CONFIG_DIR`, then `~/.shine` to locate your
user configuration and state. Preset management and completion select the first applicable
base source in this order.

1. `SHINE_PRESETS` for this invocation
2. `presets_dir` from the selected user `config.toml`, relative to that file's directory
3. The `presets/` subdirectory of a custom runtime, which may be empty or absent
4. Built-in presets for `~/.shine`, even when you select that directory explicitly

If an explicit source is missing, restore it or change the selection. Shine does not fall
back to another source. To keep using your own files in `~/.shine/presets/`, review them
and select that directory explicitly with `shine preset link ~/.shine/presets`.

An external preset or overlay root may be a symbolic link; changing its destination requires
review again. Broken root links are errors. Links inside the preset tree are not included;
use ordinary files and directories. Special files such as sockets or devices are rejected.

External Shell presets default to `snapshot` mode: source edits take effect only after
`shine update` and `shine upgrade`. Use `external_shell_mode = "live"` only for development;
source edits then take effect on the next invocation and require development trust. Changes to
`target`, `runtime`, `transforms`, or `env` still need `shine upgrade` to refresh installed commands.
Switching snapshot/live mode also requires upgrading installed commands; follow
[external Shell deployment](../guides/custom-presets.md#choose-how-external-shell-presets-are-deployed).

After upgrading Shine, run `shine --config-dir <DIR> upgrade shell/<CATEGORY>` for each
installation that uses Bun or live rendering. Use the configuration directory that owns the
commands. Running an old command or inspecting it leaves its launcher unchanged, so it may
still use the caller's configuration. Shine 2.14.2 cannot read the Shell installation record
once it contains a new runtime-bound launcher.
For functions and completions, [refresh and verify your shell integration](../guides/shell-presets.md#refresh-shell-integration).

Updated launchers use the installation's user environment for rendering. Bun commands can
take declared inputs from the caller's project. Without declared inputs, ordinary Bun commands
run directly and pass the installation directory to nested Shine calls via `SHINE_CONFIG_DIR`.

An overlay replaces files at matching relative paths over the chosen base instead of replacing the
whole tree. `presets_overlay_dir` and `presets_overlay_git` are mutually exclusive; use
`shine preset overlay link` to configure them safely. `presets_overlay_git` and
`presets_overlay_git_branch` belong to the user's `config.toml`. Run `shine preset overlay info`
to check the user selection from any directory.
A Git overlay becomes active after the link command clones it, or after a successful
`shine preset pull` when configured manually. Later pulls forcibly mirror its checkout, so never
edit `~/.shine/overlay/` directly.

## Environment value precedence

Shared templates use layers 1–4. Execution commands such as `shine env get` also use
layers 5–6. Only the user overlay supplies layer 2.
Later layers override earlier values.

1. built-in defaults (runtime fallback only);
2. active overlay `shine.env.toml` (shared baseline);
3. global `config.toml` `[env]`;
4. global `shine.env.toml`;
5. project `shine.config.toml` `[env]`;
6. project `shine.env.toml`.

`SHINE_CONFIG_DIR` changes the global root from `~/.shine/`. An explicitly saved value stays in
effect even when it equals a default; delete it from its layer to inherit again.
A lone `shine.env.toml` does not define a project. Only the nearest `shine.config.toml` defines the
project root and its env file; ancestor projects are not merged.

Use `shine env explain KEY` for the value source, description source, override chain, and default
write target. It hides all values unless `--reveal` is given and never decrypts. For older
installations, see [upgrade and rollback steps](../guides/upgrading.md#from-23x-or-earlier-environment-layering).

An override file has no `[env]` header:

```toml
HTTP_PROXY_PORT = "7890"
PROXY_HOST = { value = "127.0.0.1", description = "Local proxy host" }
```

## Workspace environments

`shine.workspace.toml` declares modes, ordered environment sources, and shared encryption
recipients:

```toml
version = 2

[env]
modes = ["development", "production"]
default_mode = "development"
override_process_env = false
files = [
  ".env.shine.toml",
  ".env.local.shine.toml",
  ".env.{mode}.shine.toml",
  ".env.{mode}.local.shine.toml",
]

[env.encryption]
gpg_recipients = ["user@example.com", "team-backup@example.com"]
# Or use age:
# backend = "age"
# age_recipients = ["age1tag1qexample...", "age1qteammate..."]
```

Sources merge in list order. Current process variables win by default;
`env.override_process_env = true` lets workspace values replace them.

When sealing sources or file groups with GPG or age, Shine reads the backend and its
recipient list from `[env.encryption]`. The same rules apply when writing an ordinary
environment cache. Shine looks up each missing setting in the nearest
`shine.config.toml` starting from the selected workspace directory,
then in your user settings. If you run from project A with `--workspace` pointing to project B,
check B's settings before sharing the ciphertext. Explicit `--backend` and `--recipient` options
on `shine env secret seal` take priority.

Keep shared team recipient lists in `[env.encryption]`. Recipients are public information.
Keep private identity files and machine-local `age_identity`/`age_identities` paths out of
the shared repository.

Create a source with plaintext entries and secrets to enter during sealing:

```toml
version = 1

[plain]
PUBLIC_VALUE = "example"

[secret]
API_TOKEN = false
```

| Source entry | Meaning |
| --- | --- |
| `[plain]` string | A non-secret value |
| `[secret]` value `false` | Prompt for the value during the next `shine env secret seal` |
| `[secret]` value `true` | Retain a value already sealed in this source |
| `[secret]` string | Plaintext waiting to be sealed; do not commit it |
| `[payload].data` | Encrypted content written by Shine; do not fill it in manually |

Sealing encrypts pending values and changes their entries to `true`. `shine env run` combines
plain and decrypted values in source order.

Changing the effective backend or recipient list invalidates the ordinary workspace cache.
It does not re-encrypt your source files. If you cancel cache decryption or it fails,
`shine env run` stops without retrying from the sources.

Check access to the selected key. If cache decryption keeps failing, move only the
cache file named in the error aside and rerun the command. Shine reads the sources
again, so you still need the keys for any encrypted sources. If only the cache
update fails, Shine warns you and runs the command with the values it read.

`shine env run --with KEY[=ALIAS]` looks up `KEY_SECRET` and then `KEY` in the environment
of the directory where you run the command. Even with `--workspace` or `--file-group`,
these explicit values use your user preference for hybrid decryption and override
workspace and process values.

## Hybrid workspace encryption

`env.encryption.backend = "hybrid"` requires both workspace `gpg_recipients` and
`age_recipients`, each with a nonblank entry. GPG entries must be locally available
full 40-hex primary public-key fingerprints. Global recipients are not merged.
Merely configuring both lists does not enable hybrid.

If the workspace specifies `backend = "hybrid"` or an environment source contains
hybrid ciphertext, `shine env run` encrypts the local cache only for the selected
backend's workspace recipients. If that list is missing or empty, Shine reads the
source files directly and skips the cache. Hybrid secrets used only in file groups
or `--with` mappings do not change how the environment is cached.

Set `hybrid_decrypt_backend = "gpg"` or `"age"` in global `config.toml`.
Local workspace operations may override this field in `shine.config.local.toml`
next to the workspace; an absent file or field inherits the global preference.
Shared `shine.config.toml` cannot override or save it. Ignore the personal file in
Git; it accepts only this field and rejects malformed or unknown fields. The
preference applies only to hybrid decryption and does not authorize secret access.
SSH broker uses the decrypting machine's choice, not remote personal configuration.
Global `secret_backend` accepts only `gpg` or `age`.

See [Encrypt secrets and project workspaces](../guides/secrets-and-workspaces.md) for setup and authorization requirements.

## Workspace file groups

Workspace version 3 supports `file_groups.<name>.files`; version 2 does not:

```toml
version = 3

[env.encryption]
backend = "age"
age_recipients = ["age1qteammate..."]

[[file_groups.signing.files]]
source = "secrets/{mode}/signing.key.age"
target = ".secrets/{mode}/signing.key"
```

| Setting | Requirement |
| --- | --- |
| Group name | Letters, digits, hyphens, and underscores; each group must contain files |
| `source` | Encrypted file path |
| `target` | Plaintext file path |
| Paths | Relative to the workspace directory; `{mode}` is supported |
| `env.files` | Optional when file groups are present |
| Encryption | Shared `[env.encryption]` settings, without per-group or per-mode overrides |

See [temporary secret files](../guides/secrets-and-workspaces.md#workspace-secret-files) for sealing,
execution, export, path restrictions, and plaintext cleanup.

## Managed directories

These paths are under the global root, normally `~/.shine/`:

| Path | Use |
| --- | --- |
| `config.toml` | Global settings |
| `shine.env.toml` | Global environment overrides |
| `bin/` | Installed command entries; keep this directory on `PATH` |
| `presets/` | Runtime presets, grouped into `app/`, `shell/`, and `sys/` |
| `overlay/` | Shine-managed Git overlay; edit its upstream repository, not this copy |

Shine also keeps installation records, recovery files, and write locks (`config-write.lock`) here.
Do not delete them manually and expect Shine to rediscover old installations. Use the corresponding
`uninstall --dry-run` and `uninstall` commands. For leftover `http/` files from the retired service,
follow [HTTP service migration](../guides/upgrading.md#retire-an-older-local-http-service).

### Concurrent writes and locks

Even for `shine init` and project Env edits, Shine acquires `config-write.lock` in the selected
configuration directory (default `~/.shine/`). If waiting times out after 30 seconds, let the other
operation finish and retry rather than deleting the lock. Finish all Shine writes before upgrading
or downgrading, and use one version and configuration directory for concurrent project edits.
If Git reports an unexpected legacy lock file such as `.shine.env.toml.shine.lock`, check its origin
before removing it.
